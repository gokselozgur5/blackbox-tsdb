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
        for values in output.values() {
            if values
                .iter()
                .any(|(t_ns, _)| crate::tombstone::covers(&self.tombstones, *t_ns))
            {
                return Err(Error::ReplayMismatch);
            }
        }
        let paths: std::collections::HashSet<_> =
            plan.inputs.iter().map(|input| input.sealed.path).collect();
        let mut segments = Vec::new();
        for segment in self.sealed.iter() {
            let selected = segment
                .path
                .as_deref()
                .is_some_and(|path| paths.contains(path));
            let mut samples = read_samples(&segment.image).map_err(Error::InvalidSegment)?;
            for values in samples.values_mut() {
                values.retain(|(t_ns, _)| !crate::tombstone::covers(&self.tombstones, *t_ns));
            }
            samples.retain(|series, values| {
                !values.is_empty() && (output.contains_key(series) || selected)
            });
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
    use crate::{
        retire::{same_destination, same_file},
        seal::SealError,
    };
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
                    .is_some_and(|existing| {
                        same_destination(existing, candidate) || same_file(existing, candidate)
                    })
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

/// The list for an output: every input and what each input stood for itself.
fn replaced_images(
    snapshot: &Snapshot,
    selected: &[bool],
) -> std::io::Result<Vec<crate::replaces::Replaced>> {
    use crate::replaces::{read, Replaced};

    let mut entries = Vec::new();
    for (segment, _) in snapshot.sealed.iter().zip(selected).filter(|(_, s)| **s) {
        if let Some(path) = &segment.path {
            entries.push(Replaced::new(path, &segment.image));
            entries.extend(read(path, &segment.image)?);
        }
    }
    Ok(entries)
}

fn discard_unpublished(path: &std::path::Path) -> Result<(), Error> {
    use crate::seal::SealError;

    for candidate in [path.to_path_buf(), path.with_extension("seg.tmp")] {
        crate::retire::unlink_file(&candidate)
            .map_err(|error| Error::Storage(SealError::Inspect(error)))?;
    }
    crate::replaces::remove_orphan(path).map_err(|error| Error::Storage(SealError::Inspect(error)))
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

impl super::Engine {
    /// Publish a caller-encoded replacement for a plan from the pinned snapshot.
    ///
    /// The storage must exclusively own its stable filesystem destination and
    /// staging path under the same rules as [Self::seal_file]. Both paths must
    /// start absent. After an interruption leaves either path present, retry
    /// with a fresh destination. Inputs remain readable until publication and
    /// stay on disk until all older snapshots release them and cleanup runs.
    pub fn compact_with(
        &self,
        basis: &Snapshot,
        plan: &CompactionPlan<'_>,
        storage: &mut impl crate::seal::SealStorage,
        image: Vec<u8>,
    ) -> Result<(), Error> {
        use crate::{
            seal::{seal, SealError},
            snapshot::PublishedSegment,
        };
        use std::{io::ErrorKind, sync::Arc};

        let pending = self.writer.lock().map_err(|_| Error::Poisoned)?;
        let current = self.snapshot().map_err(|_| Error::Poisoned)?;
        if !Arc::ptr_eq(&basis.sealed, &current.sealed) {
            return Err(Error::StaleSnapshot);
        }
        let (slot, selected) = current.compaction_slot(plan, &image)?;
        let path = storage
            .destination_path()
            .filter(|path| path.extension().is_some_and(|ext| ext == "seg"))
            .ok_or_else(|| Error::Storage(SealError::Inspect(ErrorKind::InvalidInput.into())))?;
        let path = super::canonical_destination(path)
            .map_err(|error| Error::Storage(SealError::Inspect(error)))?;
        fresh_destination(&path, &current, &pending)?;
        let output = Arc::new(PublishedSegment {
            level: plan.destination_level,
            image,
            path: Some(path),
            storage_path: None,
        });
        drop(pending);
        let destination = output.path.as_deref().unwrap();
        // The path is absent, so only a left-over marker can be there.
        crate::retired::claim(destination, &output.image)
            .map_err(|error| Error::Storage(SealError::Inspect(error)))?;
        replaced_images(&current, &selected)
            .and_then(|mut entries| {
                // An earlier output of the same name and image may be listed.
                let own = crate::replaces::Replaced::new(destination, &output.image);
                entries.retain(|entry| *entry != own);
                crate::replaces::write(destination, &output.image, &entries)
            })
            .map_err(|error| Error::Storage(SealError::Write(error)))?;
        seal(storage, &output.image, || ()).map_err(Error::Storage)?;
        let mut pending = self.writer.lock().map_err(|_| Error::Poisoned)?;
        let live = self.snapshot().map_err(|_| Error::Poisoned)?;
        if !Arc::ptr_eq(&basis.sealed, &live.sealed) {
            discard_unpublished(output.path.as_deref().unwrap())?;
            return Err(Error::StaleSnapshot);
        }
        let (next, retired) = replace_segments(live, slot, selected, Arc::clone(&output));
        *self.state.lock().map_err(|_| Error::Poisoned)? = next;
        pending.extend(retired);
        Ok(())
    }
}

impl super::Engine {
    /// Publish the replacement to a fresh managed file in a private directory.
    ///
    /// The ownership and retry rules of [Self::compact_with] apply.
    pub fn compact_file(
        &self,
        basis: &Snapshot,
        plan: &CompactionPlan<'_>,
        destination: &std::path::Path,
        image: Vec<u8>,
    ) -> Result<(), Error> {
        let path = super::canonical_destination(destination)
            .map_err(|error| Error::Storage(crate::seal::SealError::Inspect(error)))?;
        self.compact_with(basis, plan, &mut crate::seal::FileSeal::new(path), image)
    }

    /// Publish a replacement only when its length fits the output budget.
    ///
    /// An oversized image is rejected before any destination write, so every
    /// original input remains readable.
    pub fn compact_file_with_output_limit(
        &self,
        basis: &Snapshot,
        plan: &CompactionPlan<'_>,
        destination: &std::path::Path,
        image: Vec<u8>,
        max_output_bytes: u64,
    ) -> Result<(), Error> {
        if image.len() as u64 > max_output_bytes {
            return Err(Error::OutputBudget);
        }
        self.compact_file(basis, plan, destination, image)
    }
}
