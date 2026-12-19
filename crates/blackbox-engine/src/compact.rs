use crate::{
    compaction::{plan_compaction, CompactionPlan, PublishCompactionError as Error},
    rewrite::{insertion_slot, read_samples},
    snapshot::Snapshot,
};

impl Snapshot {
    pub(super) fn compaction_slot(
        &self,
        plan: &CompactionPlan<'_>,
        image: &[u8],
    ) -> Result<(usize, Vec<bool>), Error> {
        let source = plan
            .destination_level
            .checked_sub(1)
            .ok_or(Error::InvalidPlan)?;
        let inventory = self.levels().map_err(Error::InvalidSegment)?;
        let expected = plan_compaction(&inventory, source, plan.total_bytes)
            .map_err(|_| Error::InvalidPlan)?;
        if expected.as_ref() != Some(plan) {
            return Err(Error::InvalidPlan);
        }

        let output = read_samples(image).map_err(Error::InvalidSegment)?;
        let paths: std::collections::HashSet<_> =
            plan.inputs.iter().map(|input| input.sealed.path).collect();
        let mut segments = Vec::new();
        for segment in self.sealed.iter() {
            let selected = segment
                .path
                .as_deref()
                .is_some_and(|path| paths.contains(path));
            let mut samples = read_samples(&segment.image).map_err(Error::InvalidSegment)?;
            samples.retain(|series, _| output.contains_key(series) || selected);
            segments.push((samples, selected));
        }
        let slot = insertion_slot(&segments, &output).ok_or(Error::ReplayMismatch)?;
        Ok((
            slot,
            segments.into_iter().map(|(_, selected)| selected).collect(),
        ))
    }
}

fn fresh_destination(
    path: &std::path::Path,
    state: &Snapshot,
    retired: &[crate::retire::RetiredSegment],
) -> Result<(), Error> {
    use crate::{retire::same_destination, seal::SealError};
    use std::{fs, io};

    for candidate in [path, &path.with_extension("seg.tmp")] {
        if retired
            .iter()
            .any(|segment| segment.reserves_alias(candidate))
            || state.sealed.iter().any(|segment| {
                segment
                    .path
                    .as_deref()
                    .or(segment.storage_path.as_deref())
                    .is_some_and(|existing| same_destination(existing, candidate))
            })
        {
            return Err(Error::Storage(SealError::Collision));
        }
        match fs::symlink_metadata(candidate) {
            Ok(_) => return Err(Error::Storage(SealError::Collision)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::Storage(SealError::Inspect(error))),
        }
    }
    Ok(())
}

fn replace_segments(
    mut snapshot: Snapshot,
    slot: usize,
    selected: Vec<bool>,
    output: std::sync::Arc<crate::snapshot::PublishedSegment>,
) -> (Snapshot, Vec<crate::retire::RetiredSegment>) {
    use crate::retire::RetiredSegment;
    use std::sync::Arc;

    let mut retained = Vec::with_capacity(snapshot.sealed.len());
    let mut retired = Vec::new();
    for (index, (segment, selected)) in snapshot.sealed.iter().zip(selected).enumerate() {
        if index == slot {
            retained.push(Arc::clone(&output));
        }
        if let Some(path) = segment.path.as_ref().filter(|_| selected) {
            retired.push(RetiredSegment::new(path.clone(), segment));
        } else {
            retained.push(Arc::clone(segment));
        }
    }
    if slot == snapshot.sealed.len() {
        retained.push(output);
    }
    snapshot.sealed = Arc::new(retained);
    (snapshot, retired)
}
