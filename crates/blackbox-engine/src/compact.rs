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
