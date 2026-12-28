#[path = "compact.rs"]
mod compact;
#[path = "pin_report.rs"]
mod pin_report;

pub use pin_report::PinReport;

use crate::{
    budget::BudgetError,
    checkpoint,
    expire::{expired_paths, mark_expired, ExpireError},
    head::{Head, HeadError, RestoreError},
    replaces::{self, Replaced},
    retention::RetentionPolicy,
    retire::{self, same_destination, same_file, RetiredSegment},
    seal::{seal, Destination, FileSeal, SealError, SealStorage},
    snapshot::{PublishedSegment, Snapshot},
};
use blackbox_segment::footer::SegmentView;
use blackbox_wal::{
    crc32c, AppendError, AppendIo, MarkKind, Sample, SealMark, SeriesId, WalAppender, WalHeader,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

/// In-process coordination for WAL-backed ingestion and point-in-time reads.
pub struct Engine {
    state: Mutex<Snapshot>,
    writer: Mutex<Vec<RetiredSegment>>,
    /// Names of the files that [Self::recover] was given.
    reserved: Vec<PathBuf>,
    /// Records of the log that are known not to be in the head.
    outside: Mutex<Outside>,
}

// `count` holds the records of the log in use that are not in the head and
// `foreign` the samples of the head that are not records of that log; `log`
// is its (created_ns, written_end). `failed` is the start of the last surviving
// frame of a failed append. `shrunk` tells that the foreign samples arose
// because a log with the same created_ns became shorter. Changes need the writer
// lock.
#[derive(Clone, Default)]
struct Outside {
    count: usize,
    foreign: usize,
    log: Option<(i64, usize)>,
    failed: Option<usize>,
    shrunk: bool,
    /// The committed mark of the last checkpointed seal, if writing it failed.
    unacknowledged: Option<SealMark>,
}

impl Outside {
    fn follow(&mut self, created_ns: i64, end: usize, held: usize) {
        if self.log == Some((created_ns, end)) {
            return;
        }
        let failed = self.failed.take();
        match self.log {
            // A repair that dropped only that frame leaves the same log.
            Some((created, last)) if created == created_ns && end < last && failed == Some(end) => {
                self.count = self.count.saturating_sub(1);
            }
            Some((created, last)) if created != created_ns || end < last => {
                self.count = 0;
                self.foreign = held;
                self.shrunk = created == created_ns;
            }
            _ => {}
        }
        self.log = Some((created_ns, end));
    }
}

impl Engine {
    /// Take ownership of the head containing the current acknowledged samples.
    pub fn new(head: Head) -> Self {
        Self {
            state: Mutex::new(Snapshot {
                head: Arc::new(head),
                sealed: Arc::default(),
                tombstones: Arc::default(),
            }),
            writer: Mutex::default(),
            reserved: Vec::new(),
            outside: Mutex::default(),
        }
    }

    /// Rebuild an engine from sealed images and their WAL.
    ///
    /// Supply images in publication order and a head carrying the limits.
    /// Restored images have no registered file, so retention skips them:
    /// this call takes bytes only. Use [Self::recover] to register files.
    /// It cannot read retired markers either: leave out every image for which
    /// [is_retired](crate::retired::is_retired) is true.
    /// See [Head::restored] and [Head::replayed] for the input contract.
    ///
    /// Every generation needs its own destination name. This call learns no
    /// file names, so it cannot read replaces lists and publishes compaction
    /// inputs next to their output. For the same reason a later seal into the
    /// name of an older file with the same bytes reports success without
    /// writing a second copy.
    ///
    /// Images equal to the image of a retried seal are refused with
    /// `ReplacedImage` when there are more of them than this log committed.
    /// An image sealed under an earlier log counts as supplied, but its seal
    /// does not count as committed, so a complete set can be refused.
    pub fn reopen(head: Head, sealed: Vec<Vec<u8>>, wal: &[u8]) -> Result<Self, RestoreError> {
        let head = head.restored(&sealed)?.replayed(wal)?;
        checkpoint::scan(wal)?
            .refuse_replaced(&sealed)
            .map_err(RestoreError::Checkpoint)?;
        let created_ns = WalHeader::decode(wal)
            .map_err(RestoreError::Wal)?
            .created_ns;
        let outside = Outside {
            log: Some((created_ns, wal.len())),
            ..Outside::default()
        };
        let sealed = sealed.into_iter().map(|image| (None, image));
        Ok(Self {
            outside: Mutex::new(outside),
            ..Self::with_images(head, sealed)
        })
    }

    fn with_images(head: Head, sealed: impl Iterator<Item = (Option<PathBuf>, Vec<u8>)>) -> Self {
        let sealed = sealed.map(|(path, image)| {
            Arc::new(PublishedSegment {
                level: 0,
                image,
                path,
                storage_path: None,
            })
        });
        Self {
            state: Mutex::new(Snapshot {
                head: Arc::new(head),
                sealed: Arc::new(sealed.collect()),
                tombstones: Arc::default(),
            }),
            writer: Mutex::default(),
            reserved: Vec::new(),
            outside: Mutex::default(),
        }
    }

    /// [Self::reopen] for a log the engine may write to and sealed files whose
    /// names are known. A seal that [Self::seal_file_checkpointed] left open is
    /// decided from those files and the decision is written to the log.
    ///
    /// Supply every published file of the log: a seal whose file is left out is
    /// recorded as never published.
    ///
    /// The supplied paths are registered for retention, and their names are
    /// refused as seal destinations. Supply each file once, under the ownership
    /// rules of [Self::seal_file]: [Self::expire] queues these files for
    /// removal. Levels are not recorded on disk, so every restored segment
    /// comes back at level 0.
    ///
    /// A file named by `ReplacedSeal` is the one exception to supplying every
    /// published file. A file that retention removed counts as left out. If a
    /// later seal reused its file name for an identical image, that seal is
    /// recorded as never published.
    ///
    /// A supplied file that [Self::expire] marked as retired counts as
    /// published for the log, stays out of the inventory and is queued for
    /// [Self::retry_retired].
    ///
    /// An image that the [replaces] list of a supplied file names is treated
    /// the same way. A file's own entry in its list is ignored. A list that
    /// cannot be read fails with `Replaces` and changes nothing.
    /// When two files list each other, only the one with the longer list, the
    /// later output, is published. With lists of equal length both are.
    ///
    /// [replaces]: crate::replaces
    pub fn recover<B: AppendIo + ?Sized>(
        head: Head,
        sealed: Vec<(PathBuf, Vec<u8>)>,
        wal: &mut B,
    ) -> Result<Self, RestoreError> {
        let bytes = wal
            .read_snapshot()
            .map_err(|error| HeadError::Wal(AppendError::Io(error.kind())))
            .map_err(RestoreError::Head)?;
        let created_ns = WalHeader::decode(&bytes)
            .map_err(RestoreError::Wal)?
            .created_ns;
        let (paths, images): (Vec<_>, Vec<_>) = sealed.into_iter().unzip();
        let mut log = checkpoint::scan(&bytes)?;
        let decided = log
            .decide(&paths, &images)
            .map_err(RestoreError::Checkpoint)?;
        let head = head.restored(&images)?.replay(&log.unsealed)?;
        // Read before the log is written, so that a damaged marker changes nothing.
        let retired = paths
            .iter()
            .zip(&images)
            .map(|(path, image)| {
                crate::retired::is_retired(path, image).map_err(|error| RestoreError::Marker {
                    path: path.clone(),
                    kind: error.kind(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut lists = Vec::new();
        for (path, image) in paths.iter().zip(&images) {
            let entries = replaces::read(path, image).map_err(|error| RestoreError::Replaces {
                path: path.clone(),
                kind: error.kind(),
            })?;
            // Queuing the file that owns the list would remove the only copy.
            let own = Replaced::new(path, image);
            let entries: Vec<_> = entries.into_iter().filter(|entry| *entry != own).collect();
            lists.push((own, entries));
        }
        // With a reused name two files can list each other. The later output
        // has the longer list and stays; files with equal lists both stay.
        let replaced: Vec<_> = lists
            .iter()
            .map(|(own, entries)| {
                lists.iter().any(|(other, listed)| {
                    listed.contains(own)
                        && (!entries.contains(other) || listed.len() > entries.len())
                })
            })
            .collect();
        if let Some((mark, found)) = decided {
            let file = |i: usize| (paths[i].as_path(), images[i].as_slice());
            let files: Vec<_> = found.into_iter().map(file).collect();
            checkpoint::settle(wal, &mark, &files).map_err(RestoreError::Checkpoint)?;
        }
        let paths: Vec<_> = paths
            .into_iter()
            .map(|path| canonical_destination(&path).unwrap_or(path))
            .collect();
        // Retired and replaced files are not published, only queued for removal.
        let mut pending = Vec::new();
        let files = paths
            .iter()
            .cloned()
            .zip(images)
            .zip(retired.into_iter().zip(replaced));
        let live = files.filter_map(|((path, image), (retired, replaced))| {
            if retired || replaced {
                pending.push(RetiredSegment::released(path, image.len() as u64));
                return None;
            }
            Some((Some(path), image))
        });
        let engine = Self::with_images(head, live);
        Ok(Self {
            writer: Mutex::new(pending),
            reserved: paths,
            outside: Mutex::new(Outside {
                log: Some((created_ns, bytes.len())),
                ..Outside::default()
            }),
            ..engine
        })
    }

    /// Pin the current view so later writes cannot change it.
    pub fn snapshot(&self) -> Result<Snapshot, EngineError> {
        let state = self.state.lock().map_err(|_| EngineError::Poisoned)?;
        Ok(state.clone())
    }

    /// Hide an inclusive time range from later snapshots.
    ///
    /// Older snapshots keep the samples they already observed. The marker stays
    /// until those generations release and no remaining data overlaps the range.
    pub fn delete_range(
        &self,
        start_ns: i64,
        end_ns: i64,
    ) -> Result<(), crate::tombstone::TombstoneError> {
        use crate::tombstone::{Marker, TimeRange, TombstoneError};

        if start_ns > end_ns {
            return Err(TombstoneError::ReversedBounds { start_ns, end_ns });
        }
        let _writer = self.writer.lock().map_err(|_| TombstoneError::Poisoned)?;
        let mut state = self.state.lock().map_err(|_| TombstoneError::Poisoned)?;
        let mut next = state.clone();
        Arc::make_mut(&mut next.tombstones).push(Marker {
            range: TimeRange { start_ns, end_ns },
            covered: Arc::downgrade(&state.sealed),
        });
        *state = next;
        Ok(())
    }

    /// Drop deletion markers whose covered generations and overlapping data are gone.
    pub fn reclaim_tombstones(&self) -> Result<usize, crate::tombstone::TombstoneError> {
        use crate::tombstone::TombstoneError;

        let _writer = self.writer.lock().map_err(|_| TombstoneError::Poisoned)?;
        let mut state = self.state.lock().map_err(|_| TombstoneError::Poisoned)?;
        let before = state.tombstones.len();
        let mut kept = Vec::new();
        for marker in state.tombstones.iter() {
            let pinned = match marker.covered.upgrade() {
                Some(generation) if !Arc::ptr_eq(&generation, &state.sealed) => true,
                Some(generation) => Arc::strong_count(&generation) > 1,
                None => false,
            };
            let live = state
                .overlaps_live_data(marker.range)
                .map_err(TombstoneError::Segment)?;
            if pinned || live {
                kept.push(marker.clone());
            }
        }
        let dropped = before - kept.len();
        if dropped != 0 {
            let mut next = state.clone();
            next.tombstones = Arc::new(kept);
            *state = next;
        }
        Ok(dropped)
    }

    /// Publish the retained managed segments and queue expired files for cleanup.
    ///
    /// Supply a nondecreasing watermark in the sample time domain. Segments
    /// published by `seal` have no registered file and remain outside retention.
    ///
    /// A `<file>.retired` marker is durable for every expired file before the
    /// new inventory is published, so [Self::recover] leaves the file out. If
    /// a marker cannot be written, nothing is retired.
    pub fn expire(&self, policy: RetentionPolicy, watermark_ns: i64) -> Result<usize, ExpireError> {
        let mut pending = self.writer.lock().map_err(|_| ExpireError::Poisoned)?;
        // Only the holder of the writer lock changes the state, so readers need
        // not wait while the markers are written.
        let current = self
            .state
            .lock()
            .map_err(|_| ExpireError::Poisoned)?
            .clone();
        let paths = expired_paths(&current, policy, watermark_ns)?;
        let count = paths.len();
        if count != 0 {
            mark_expired(&current, &paths)?;
            let mut next = current.clone();
            Arc::make_mut(&mut next.sealed).retain(|segment| {
                if let Some(path) = segment
                    .path
                    .as_ref()
                    .filter(|path| paths.contains(path.as_path()))
                {
                    pending.push(RetiredSegment::new(path.clone(), segment));
                    false
                } else {
                    true
                }
            });
            *self.state.lock().map_err(|_| ExpireError::Poisoned)? = next;
        }
        Ok(count)
    }

    /// Remove expired files and compaction inputs whose last pinned snapshot has been released.
    pub fn retry_retired(&self) -> Result<(), ExpireError> {
        self.retry_retired_with(retire::unlink_file)
    }

    /// Retry cleanup using a caller-provided storage operation.
    ///
    /// The operation must durably remove the specified file, treating an
    /// already absent file as success. It must not call engine writer methods or
    /// [`Self::pin_report`].
    /// It is not called again for a file that it already removed, even if it
    /// returned an error; later retries only sync the parent directory.
    pub fn retry_retired_with(
        &self,
        unlink: impl FnMut(&Path) -> std::io::Result<()>,
    ) -> Result<(), ExpireError> {
        let mut pending = self.writer.lock().map_err(|_| ExpireError::Poisoned)?;
        retire::retry(&mut pending, unlink)
    }

    /// Durably append a sample before making it visible to subsequent snapshots.
    pub fn append<B: AppendIo + ?Sized>(
        &self,
        wal: &mut WalAppender<'_, B>,
        series: SeriesId,
        sample: Sample,
    ) -> Result<(), EngineError> {
        let _writer = self.writer.lock().map_err(|_| EngineError::Poisoned)?;
        let mut state = self.state.lock().map_err(|_| EngineError::Poisoned)?;
        let written = wal.written_end();
        let created = wal.created_ns();
        let held = state.head.sample_total();
        self.outside()?.follow(created, written, held);
        let result = Arc::make_mut(&mut state.head).append(wal, series, sample);
        // The frame of a failed append can survive without reaching the head.
        let survived = result.is_err() && wal.written_end() > written;
        let mut outside = self.outside()?;
        outside.follow(created, wal.written_end(), held);
        if survived {
            outside.count += 1;
            outside.failed = Some(written);
        }
        result.map_err(EngineError::Append)
    }

    /// Publish the active generation to its own stable segment destination.
    ///
    /// Serialize access to the destination and retry a failed publication with
    /// the same image before appending again. WAL rotation remains caller-owned.
    /// The engine takes ownership of the image and reserves its capacity before
    /// storage access. After successful publication, snapshots share the same
    /// allocation as an archive outside the ingestion budget.
    ///
    /// Under budget pressure, sealing can reclaim unused sample capacity from
    /// buffers owned exclusively by the active head. Callers must leave enough
    /// headroom for the image capacity and the remaining live buffers to fit
    /// together, including any buffers pinned by readers.
    pub fn seal(&self, storage: &mut impl SealStorage, image: Vec<u8>) -> Result<(), EngineError> {
        self.publish_segment(storage, image, None, 0, self.count_unmarked())
    }

    /// Seal into a private directory and register the file for retention.
    ///
    /// Give this engine exclusive control of the destination and its staging
    /// path. Use one spelling per physical destination, including on
    /// case-insensitive filesystems. Keep the directory and its ancestors
    /// stable until cleanup succeeds.
    /// Retry failed publication with the same destination and image.
    pub fn seal_file(&self, path: &Path, image: Vec<u8>) -> Result<(), EngineError> {
        self.seal_file_at_level(path, image, 0)
    }

    /// Seal a managed file at the given level under the ownership rules of
    /// [Self::seal_file].
    pub fn seal_file_at_level(
        &self,
        path: &Path,
        image: Vec<u8>,
        level: u32,
    ) -> Result<(), EngineError> {
        let path = canonical_destination(path).map_err(inspect_destination)?;
        let storage = &mut FileSeal::new(path.clone());
        self.publish_segment(storage, image, Some(path), level, self.count_unmarked())
    }

    /// [Self::seal_file] with seal marks in `wal`, so that reopening can tell
    /// which of its records the segment covers.
    ///
    /// `wal` must be the log that holds the unsealed samples of this engine.
    /// A log with more unsealed records than the image and this engine account
    /// for is refused with `UnsealedRecords` before anything is written.
    /// The surviving frame of a failed append through this engine is covered by
    /// the seal and not read back: that append was never acknowledged. Samples
    /// appended before a log rotation do not count for the new log. The check
    /// compares counts, so it can miss records of another writer when the head
    /// holds more than the log still counts, as after a restart that followed a
    /// committed mark which reached the log although its sync failed.
    /// A rotated log needs its own `created_ns`: a log with the same value and
    /// at least the same length is taken for the old one. So is one that ends
    /// where the frame of a failed append began: after an append of 100 and a
    /// failed append of 101, a replacement log that holds only 102 of another
    /// engine lets the seal of 100 succeed and cover 102.
    ///
    /// A repair that drops an acknowledged frame leaves the same `created_ns` and
    /// a shorter log, so it is taken for a replaced log and the seal is refused
    /// on every retry, even when the log holds no unsealed record. To continue,
    /// seal with [Self::seal_file] and rotate to a log with a new `created_ns`;
    /// checkpointed seals then work again.
    ///
    /// Retry a failed publication as for [Self::seal_file], through a new
    /// appender if writing a mark failed. The name of `path` must be 1 to 218
    /// bytes of UTF-8.
    /// Retry with the same destination. After a retry under another name,
    /// recovery refuses the first file if it was published.
    ///
    /// If the sync of the committed mark fails, the next checkpointed seal of
    /// this engine first writes the aborted form of that mark, so that the
    /// first file is refused too when a failed append repeated one of its
    /// samples. From that mark on, recovery can refuse the file although no
    /// other segment holds its samples; they are in the log. This lasts until
    /// the begin mark of a retry under the same name, or until a retry under
    /// another name publishes its file. A failed write or sync of a mark
    /// counts like a crash. To continue, remove the file that the error names
    /// and recover again.
    ///
    /// Marks store the file name without its directory. Do not reuse a file
    /// name in another directory for the same log, not even after retention
    /// removed the first file.
    ///
    /// Every generation needs its own destination name, across restarts too.
    /// After [Self::recover] the names of the supplied files are refused; a
    /// name that was not supplied is not known to be used.
    pub fn seal_file_checkpointed<B: AppendIo + ?Sized>(
        &self,
        wal: &mut WalAppender<'_, B>,
        path: &Path,
        image: Vec<u8>,
    ) -> Result<(), EngineError> {
        let path = canonical_destination(path).map_err(inspect_destination)?;
        let mark = path
            .file_name()
            .and_then(|name| {
                SealMark::begin(image.len() as u64, crc32c(&image), name.as_encoded_bytes())
            })
            .ok_or_else(|| inspect_destination(std::io::ErrorKind::InvalidInput.into()))?;
        let mut storage = FileSeal::new(path.clone());
        let destination = path.clone();
        self.publish_segment(&mut storage, image, Some(path), 0, |kind, image| {
            let record = match kind {
                MarkKind::Begin => {
                    // Never name a destination that already holds another image.
                    let found = FileSeal::new(destination.clone())
                        .destination(image)
                        .map_err(SealError::Inspect);
                    if found.map_err(EngineError::Seal)? == Destination::Different {
                        return Err(EngineError::Seal(SealError::Collision));
                    }
                    let mut outside = self.outside()?;
                    let taken_back = outside.unacknowledged.as_ref().and_then(|commit| {
                        let covered = wal.records_taken_back(commit)?;
                        Some((commit.aborted(), covered))
                    });
                    let covered = taken_back.as_ref().map_or(0, |&(_, covered)| covered);
                    let logged = wal.unsealed_records() + covered;
                    let sealed = sample_count(image);
                    let mut next = outside.clone();
                    next.follow(wal.created_ns(), wal.written_end(), sealed);
                    let lost = next.shrunk && next.foreign > 0;
                    if lost || logged + next.foreign > sealed + next.count {
                        return Err(EngineError::UnsealedRecords { logged, sealed });
                    }
                    *outside = next;
                    drop(outside);
                    // The samples of the unacknowledged commit are part of this seal.
                    if let Some((abort, _)) = taken_back {
                        wal.append_mark(&abort).map_err(EngineError::Checkpoint)?;
                    }
                    mark.clone()
                }
                _ => mark.committed(),
            };
            let written = wal.append_mark(&record);
            let mut outside = self.outside()?;
            if kind == MarkKind::Committed {
                // The mark can be in the log although its sync failed.
                outside.unacknowledged = written.is_err().then_some(record);
            }
            written.map_err(EngineError::Checkpoint)?;
            outside.follow(wal.created_ns(), wal.written_end(), sample_count(image));
            if kind == MarkKind::Committed {
                outside.count = 0;
                outside.foreign = 0;
            }
            Ok(())
        })
    }

    // Counts an unmarked seal while `publish_segment` holds the writer lock.
    fn count_unmarked(&self) -> impl FnMut(MarkKind, &[u8]) -> Result<(), EngineError> + '_ {
        |kind, image| {
            if kind == MarkKind::Committed {
                let mut outside = self.outside()?;
                let foreign = std::mem::take(&mut outside.foreign);
                outside.count += sample_count(image).saturating_sub(foreign);
                // This file holds the samples of an unacknowledged commit.
                outside.unacknowledged = None;
            }
            Ok(())
        }
    }

    // A leaf lock: take no other lock while it is held.
    fn outside(&self) -> Result<MutexGuard<'_, Outside>, EngineError> {
        self.outside.lock().map_err(|_| EngineError::Poisoned)
    }

    fn publish_segment(
        &self,
        storage: &mut impl SealStorage,
        image: Vec<u8>,
        path: Option<PathBuf>,
        level: u32,
        mut mark: impl FnMut(MarkKind, &[u8]) -> Result<(), EngineError>,
    ) -> Result<(), EngineError> {
        let pending = self.writer.lock().map_err(|_| EngineError::Poisoned)?;
        let mut state = self.state.lock().map_err(|_| EngineError::Poisoned)?;
        let storage_path = match &path {
            Some(_) => None,
            None => storage
                .destination_path()
                .map(canonical_destination)
                .transpose()
                .map_err(inspect_destination)?,
        };
        let destination = path.as_deref().or(storage_path.as_deref());
        if destination.is_some_and(|path| {
            let taken = |used: &Path| same_destination(used, path) || same_file(used, path);
            self.reserved.iter().any(|reserved| taken(reserved))
                || pending.iter().any(|segment| segment.reserves_alias(path))
                || state.sealed.iter().any(|segment| {
                    let used = segment.path.as_deref().or(segment.storage_path.as_deref());
                    used.is_some_and(taken)
                })
        }) {
            return Err(EngineError::Seal(SealError::Collision));
        }
        if !state
            .head
            .matches_segment(&image)
            .map_err(|error| EngineError::Seal(SealError::InvalidImage(error)))?
        {
            return Err(EngineError::HeadMismatch);
        }
        let claimed = destination.map(|path| crate::retired::claim(path, &image));
        if !claimed
            .transpose()
            .map_err(inspect_destination)?
            .unwrap_or(true)
        {
            return Err(EngineError::Seal(SealError::Collision));
        }
        let _pending = state
            .head
            .reserve_image(image.capacity())
            .or_else(|error| {
                let head = Arc::get_mut(&mut state.head).ok_or(error)?;
                head.compact();
                head.reserve_image(image.capacity())
            })
            .map_err(EngineError::Budget)?;
        let mut next = state.clone();
        drop(state);
        let segment = Arc::new(PublishedSegment {
            level,
            image,
            path,
            storage_path,
        });
        Arc::make_mut(&mut next.sealed).push(Arc::clone(&segment));
        next.head = Arc::new(next.head.retired());
        mark(MarkKind::Begin, &segment.image)?;
        seal(storage, &segment.image, || {
            mark(MarkKind::Committed, &segment.image)?;
            *self.state.lock().map_err(|_| EngineError::Poisoned)? = next;
            Ok(())
        })
        .map_err(EngineError::Seal)?
    }
}

/// The samples an image holds, or none if it cannot be opened.
fn sample_count(image: &[u8]) -> usize {
    SegmentView::open(image).map_or(0, |view| {
        let entries = view.directory().entries().iter();
        entries.map(|entry| entry.sample_count as usize).sum()
    })
}

fn inspect_destination(error: std::io::Error) -> EngineError {
    EngineError::Seal(SealError::Inspect(error))
}

fn canonical_destination(path: &Path) -> std::io::Result<PathBuf> {
    let name = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    Ok(parent
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()?
        .join(name))
}

/// An engine operation could not complete.
#[derive(Debug)]
pub enum EngineError {
    Poisoned,
    Append(HeadError),
    Seal(SealError),
    Budget(BudgetError),
    HeadMismatch,
    /// A seal mark could not be made durable.
    Checkpoint(AppendError),
    /// The log holds unsealed records that the image does not cover.
    UnsealedRecords {
        logged: usize,
        sealed: usize,
    },
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Budget(error) => write!(f, "seal image reservation failed: {error}"),
            Self::Seal(error) => write!(f, "seal failed: {error}"),
            Self::HeadMismatch => f.write_str("segment does not match the active head"),
            Self::Poisoned => f.write_str("engine lock poisoned"),
            Self::Append(error) => write!(f, "head append failed: {error:?}"),
            Self::Checkpoint(error) => write!(f, "seal mark write failed: {error:?}"),
            Self::UnsealedRecords { logged, sealed } => write!(
                f,
                "log holds {logged} unsealed records but the image holds {sealed}"
            ),
        }
    }
}

impl std::error::Error for EngineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Seal(error) => Some(error),
            Self::Budget(error) => Some(error),
            _ => None,
        }
    }
}
