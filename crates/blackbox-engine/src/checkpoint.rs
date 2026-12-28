//! Reading a sample log that carries seal marks.

use crate::{
    head::RestoreError,
    rewrite::{read_samples, Samples},
    seal::{seal, FileSeal, SealError},
};
use blackbox_wal::{
    crc32c, decode_record, AppendError, AppendIo, MarkKind, Sample, SealMark, SeriesId,
    WalAppender, WalHeader, WalRecord, WAL_HEADER_LEN,
};
use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// The seal marks of a log do not allow it to be restored.
#[derive(Debug, PartialEq, Eq)]
pub enum CheckpointError {
    /// The mark at `offset` does not close an open seal of the same image, and
    /// is no abort directly after the commit of that image.
    UnmatchedMark { offset: u64 },
    /// The seal begun at `offset` is unresolved; only recovery can decide it.
    OpenSeal { offset: u64 },
    /// The file that an open seal names holds another image.
    ImageMismatch(PathBuf),
    /// This file holds the image of a seal that was retried as another file,
    /// so reading it could return its samples twice.
    /// Remove the named file and recover again. The samples stay in the log or
    /// in the segment of the later seal.
    /// Do not remove a file that was sealed under an earlier log: it can have
    /// the name and image of a retried seal and still hold its own samples.
    /// Rename the file from the earlier log to a name that no seal in this log
    /// uses and recover again.
    ReplacedSeal(PathBuf),
    /// The supplied image at `index` is one more copy of the image of a
    /// retried seal than the log committed.
    /// If the segment was published under two names, leave out that image and
    /// reopen again. If every image is a separate generation, call
    /// [Engine::recover](crate::engine::Engine::recover) with the file names.
    /// It compares names without their directories, so two generations with
    /// the same image must have different file names.
    ReplacedImage { index: usize },
    /// The file of an open seal could not be published again.
    Publish(std::io::ErrorKind),
    /// The resolution of an open seal could not be made durable.
    Mark(AppendError),
}

impl From<SealError> for CheckpointError {
    fn from(error: SealError) -> Self {
        Self::Publish(match error {
            SealError::Inspect(error)
            | SealError::Write(error)
            | SealError::FileSync(error)
            | SealError::Rename(error)
            | SealError::DirectorySync(error) => error.kind(),
            SealError::Collision => std::io::ErrorKind::AlreadyExists,
            SealError::InvalidImage(_) => std::io::ErrorKind::InvalidData,
        })
    }
}

/// The samples of a log that no committed seal covers.
pub(crate) struct Log {
    pub(crate) unsealed: Vec<(SeriesId, Sample)>,
    /// An unresolved begin mark, the samples before it and its offset.
    pub(crate) open: Option<(SealMark, usize, u64)>,
    /// Unresolved begin marks that a later begin mark followed.
    followed: Vec<SealMark>,
    /// The begin marks of the committed seals and the sample records that each covers.
    committed: Vec<(SealMark, Records)>,
}

/// Sample records of a log in their order.
type Records = Vec<(SeriesId, Sample)>;

impl Log {
    /// [Self::decide] for images without file names: for a seal that a later
    /// begin mark followed, refuses more copies of its image than committed.
    pub(crate) fn refuse_replaced(&mut self, images: &[Vec<u8>]) -> Result<(), CheckpointError> {
        self.supersede(images, &held_images(images));
        for mark in &self.followed {
            let same = |(seal, _): &&(SealMark, Records)| {
                seal.image_len() == mark.image_len() && seal.image_crc() == mark.image_crc()
            };
            let seals = self.committed.iter().filter(same).count();
            let holds = |i: &usize| mark.names_image(&images[*i]);
            if let Some(index) = (0..images.len()).filter(holds).nth(seals) {
                return Err(CheckpointError::ReplacedImage { index });
            }
        }
        Ok(())
    }

    /// A commit mark can reach the log although its sync failed. The retry then
    /// commits an image with samples that its own mark does not cover.
    /// Moves the committed seals that such a retry replaced to `followed`.
    fn supersede(&mut self, images: &[Vec<u8>], held: &HeldImages) {
        let mut next = 0;
        while let Some((mark, covered)) = self.committed.get(next).cloned() {
            let (at, covered) = self.replace_earlier(&mark, images, held, next, covered);
            self.committed[at].1 = covered;
            next = at + 1;
        }
    }

    /// Replaces seals before index `end` until their records and `covered` hold
    /// every sample of the image of `mark`, counting repeats. Records that the
    /// image lacks come from failed appends. Returns the new index and records.
    fn replace_earlier(
        &mut self,
        mark: &SealMark,
        images: &[Vec<u8>],
        held: &HeldImages,
        mut end: usize,
        mut covered: Records,
    ) -> (usize, Records) {
        // Without an earlier seal, the image need not be decoded.
        if end == 0 {
            return (end, covered);
        }
        let key = (mark.image_len(), mark.image_crc());
        // An absent or unreadable image holds no samples. The decoded samples
        // are dropped as soon as they are counted.
        let samples = held.get(&key).and_then(|&i| read_samples(&images[i]).ok());
        // An ordered match of every sample means that nothing is missing.
        if samples
            .as_ref()
            .is_some_and(|image| in_order(image, &covered))
        {
            return (end, covered);
        }
        let mut missing = Missing::new(samples.as_ref());
        drop(samples);
        missing.cover(&covered);
        while !missing.0.is_empty() && end > 0 {
            end -= 1;
            let (earlier, records) = self.committed.remove(end);
            missing.cover(&records);
            covered.extend(records);
            self.followed.push(earlier);
        }
        (end, covered)
    }

    /// Decides an open seal from the supplied files. It happened if a file it
    /// names holds its image, whose samples are then dropped, and did not happen
    /// if no file has that name. Returns the mark and, if it happened, the
    /// indexes of all files with its name and image.
    /// Files of committed seals are not taken for the open seal.
    /// For a seal that a later begin mark followed, refuses more files of its
    /// name and image than the log committed, plus one when such a seal is open.
    pub(crate) fn decide(
        &mut self,
        paths: &[PathBuf],
        images: &[Vec<u8>],
    ) -> Result<Option<(SealMark, Vec<usize>)>, CheckpointError> {
        let held = held_images(images);
        self.supersede(images, &held);
        // A published open seal can be such a retry too.
        if let Some((mark, cut, _)) = self.open.clone() {
            let name = Some(OsStr::new(mark.name()));
            let holds = |i: usize| paths[i].file_name() == name && mark.names_image(&images[i]);
            if (0..paths.len()).any(holds) {
                let records = self.unsealed[..cut].to_vec();
                let end = self.committed.len();
                self.replace_earlier(&mark, images, &held, end, records);
            }
        }
        for mark in &self.followed {
            let name = Some(OsStr::new(mark.name()));
            let holds = |i: &usize| paths[*i].file_name() == name && mark.names_image(&images[*i]);
            let seals = self.committed.iter().filter(|(seal, _)| seal == mark);
            let seals = seals.count();
            let open = self.open.as_ref().is_some_and(|(open, ..)| open == mark);
            let allowed = seals + usize::from(open);
            if let Some(i) = (0..paths.len()).filter(holds).nth(allowed) {
                return Err(CheckpointError::ReplacedSeal(paths[i].clone()));
            }
        }
        let Some((mark, cut, _)) = self.open.take() else {
            return Ok(None);
        };
        let name = Some(OsStr::new(mark.name()));
        let mut named = (0..paths.len()).filter(|&i| paths[i].file_name() == name);
        // As many files with this name and image belong to committed seals.
        let seals = self.committed.iter().filter(|(seal, _)| *seal == mark);
        let seals = seals.count();
        let holds = |&i: &usize| mark.names_image(&images[i]);
        let mut files: Vec<_> = named.clone().filter(holds).collect();
        // Any of them may be the file of the open seal, so all are returned.
        if files.len() <= seals {
            files.clear();
        }
        let committed = |i: usize| {
            let mut seals = self.committed.iter();
            seals.any(|(seal, _)| seal.name() == mark.name() && seal.names_image(&images[i]))
        };
        if !files.is_empty() {
            self.unsealed.drain(..cut);
        } else if let Some(other) = named.find(|&i| !committed(i)) {
            return Err(CheckpointError::ImageMismatch(paths[other].clone()));
        }
        Ok(Some((mark, files)))
    }
}

/// The index of a supplied image by its length and checksum.
type HeldImages = HashMap<(u64, u32), usize>;

/// Hashes every image once, so that a seal finds its image without hashing.
fn held_images(images: &[Vec<u8>]) -> HeldImages {
    let entry = |(i, image): (usize, &Vec<u8>)| ((image.len() as u64, crc32c(image)), i);
    images.iter().enumerate().map(entry).collect()
}

/// Returns true if `records` hold the samples of every series in image order.
/// False does not mean that a sample is missing.
fn in_order(image: &Samples, records: &[(SeriesId, Sample)]) -> bool {
    let mut rest: HashMap<_, _> = image.iter().map(|(&id, all)| (id, &all[..])).collect();
    for (series, sample) in records {
        if let Some(left) = rest.get_mut(&series.0) {
            if left.first() == Some(&(sample.t_ns, sample.value.to_bits())) {
                *left = &left[1..];
            }
        }
    }
    rest.values().all(|left| left.is_empty())
}

/// How often each sample of an image, by series, time and value bits, is
/// not yet covered by a record.
struct Missing(HashMap<(u32, i64, u64), usize>);

impl Missing {
    fn new(image: Option<&Samples>) -> Self {
        let mut missing = HashMap::new();
        for (&series, samples) in image.into_iter().flatten() {
            for &(t_ns, value) in samples {
                *missing.entry((series, t_ns, value)).or_insert(0) += 1;
            }
        }
        Self(missing)
    }

    fn cover(&mut self, records: &[(SeriesId, Sample)]) {
        for (series, sample) in records {
            let key = (series.0, sample.t_ns, sample.value.to_bits());
            if let Some(count) = self.0.get_mut(&key) {
                *count -= 1;
                if *count == 0 {
                    self.0.remove(&key);
                }
            }
        }
    }
}

/// Records the decision on an open seal in the log, after making every file of a
/// seal that happened durable. No files means that it did not happen.
pub(crate) fn settle<B: AppendIo + ?Sized>(
    wal: &mut B,
    mark: &SealMark,
    files: &[(&Path, &[u8])],
) -> Result<(), CheckpointError> {
    let mut appender = WalAppender::open(wal).map_err(CheckpointError::Mark)?;
    for &(path, image) in files {
        let mut storage = FileSeal::new(path.to_path_buf());
        seal(&mut storage, image, || ()).map_err(|error| match error {
            SealError::Collision => CheckpointError::ImageMismatch(path.to_path_buf()),
            error => error.into(),
        })?;
    }
    let record = if files.is_empty() {
        mark.aborted()
    } else {
        mark.committed()
    };
    appender.append_mark(&record).map_err(CheckpointError::Mark)
}

/// Returns the samples of the log that no committed seal covers, without
/// writing to the log. `paths` and `images` are the sealed files, in parallel.
///
/// Committed seals are checked as [Engine::recover](crate::engine::Engine::recover)
/// checks them. An open seal is refused, because only recovery can decide it.
///
/// # Panics
///
/// Panics if `paths` and `images` differ in length.
pub fn unsealed_records(
    wal: &[u8],
    paths: &[PathBuf],
    images: &[Vec<u8>],
) -> Result<Vec<(SeriesId, Sample)>, RestoreError> {
    assert_eq!(paths.len(), images.len());
    WalHeader::decode(wal).map_err(RestoreError::Wal)?;
    let mut log = scan(wal)?;
    if let Some((.., offset)) = log.open {
        let open = CheckpointError::OpenSeal { offset };
        return Err(RestoreError::Checkpoint(open));
    }
    log.decide(paths, images)
        .map_err(RestoreError::Checkpoint)?;
    Ok(log.unsealed)
}

/// Reads the records of a log whose header has been checked.
pub(crate) fn scan(wal: &[u8]) -> Result<Log, RestoreError> {
    let mut unsealed = Vec::new();
    // The last unresolved begin mark, the samples before it and its offset.
    let mut open: Option<(SealMark, usize, u64)> = None;
    let mut followed = Vec::new();
    let mut committed = Vec::new();
    // No mark followed the last committed one.
    let mut committed_last = false;
    let mut offset = WAL_HEADER_LEN;
    while offset < wal.len() {
        let (record, consumed) =
            decode_record(&wal[offset..], offset as u64).map_err(RestoreError::Wal)?;
        match record {
            WalRecord::Sample(series, sample) => unsealed.push((series, sample)),
            WalRecord::Mark(mark) if mark.kind() == MarkKind::Begin => {
                let next = (mark, unsealed.len(), offset as u64);
                followed.extend(open.replace(next).map(|(earlier, ..)| earlier));
                committed_last = false;
            }
            // The commit was not acknowledged: its sync failed. The samples are
            // unsealed again and its file must not be read beside them.
            WalRecord::Mark(mark)
                if mark.kind() == MarkKind::Aborted
                    && committed_last
                    && committed
                        .last()
                        .is_some_and(|(begin, _): &(SealMark, Records)| {
                            mark == begin.aborted()
                        }) =>
            {
                if let Some((begin, mut records)) = committed.pop() {
                    records.append(&mut unsealed);
                    unsealed = records;
                    followed.push(begin);
                }
                committed_last = false;
            }
            WalRecord::Mark(mark) => {
                let unmatched = CheckpointError::UnmatchedMark {
                    offset: offset as u64,
                };
                let (begin, cut, _) = open
                    .take()
                    .filter(|(begin, ..)| mark == begin.committed() || mark == begin.aborted())
                    .ok_or(RestoreError::Checkpoint(unmatched))?;
                committed_last = mark.kind() == MarkKind::Committed;
                if committed_last {
                    committed.push((begin, unsealed.drain(..cut).collect()));
                }
            }
        }
        offset += consumed;
    }
    Ok(Log {
        unsealed,
        open,
        followed,
        committed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use blackbox_segment::{blocks, directory::DirectoryEntry};
    use blackbox_wal::encode_sample;

    /// A segment image of `count` samples of series 1.
    fn image_of(count: u32) -> Vec<u8> {
        let series_id = blocks::SeriesId(1);
        let sample = |t_ns| blocks::Sample { t_ns, value: 1.0 };
        let samples: Vec<_> = (0..i64::from(count)).map(sample).collect();
        let (min_t_ns, max_t_ns) = (0_i64, i64::from(count) - 1);
        let block = blocks::encode_block(series_id, &samples).unwrap();
        let mut bytes = b"BSEG\x01\0\0\0".to_vec();
        bytes.extend([min_t_ns.to_le_bytes(), max_t_ns.to_le_bytes()].concat());
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(crc32c(&bytes).to_le_bytes());
        let (offset, len) = (bytes.len() as u32, block.len() as u32);
        let entry = DirectoryEntry {
            series_id,
            sample_count: count,
            min_t_ns,
            max_t_ns,
            offset,
            len,
        };
        bytes.extend(block);
        let start = bytes.len() as u64;
        bytes.extend(entry.to_bytes());
        bytes.extend(start.to_le_bytes());
        bytes.extend(crc32c(&entry.to_bytes()).to_le_bytes());
        bytes.extend(b"GESB");
        bytes
    }

    #[test]
    fn held_samples_are_found_by_image_length_and_checksum() {
        let images = [image_of(1), image_of(2), b"unreadable".to_vec()];
        let held = held_images(&images);
        let count = |image: &Vec<u8>| {
            let index = held.get(&(image.len() as u64, crc32c(image)));
            let samples = index.map(|&i| read_samples(&images[i]).unwrap_or_default());
            samples.map(|series| series.values().map(Vec::len).sum())
        };
        let counts = images.each_ref().map(count);
        assert_eq!(counts, [Some(1), Some(2), Some(0)]);
    }

    #[test]
    fn in_order_needs_every_image_sample_in_image_order() {
        let at = |t_ns| (SeriesId(1), Sample { t_ns, value: 1.0 });
        let cases: [([i64; 2], &[i64], bool); 5] = [
            ([100, 150], &[100, 120, 150], true),
            ([100, 150], &[150], false),
            ([100, 150], &[150, 100], false),
            ([100, 100], &[100], false),
            // A version that only compares counts accepts these records.
            ([100, 150], &[150, 160], false),
        ];
        for (held, times, expected) in cases {
            let samples = held.map(|t_ns| (t_ns, 1.0_f64.to_bits())).to_vec();
            let records: Vec<_> = times.iter().copied().map(at).collect();
            let image = Samples::from([(1, samples)]);
            assert_eq!(in_order(&image, &records), expected, "{held:?} {times:?}");
        }
    }

    #[test]
    fn in_order_matches_each_series_and_value_on_its_own() {
        let at = |id, t_ns, value| (SeriesId(id), Sample { t_ns, value });
        let one = vec![(100, 1.0_f64.to_bits())];
        let two = Samples::from([(1, one.clone()), (2, vec![(200, 1.0_f64.to_bits())])]);
        let single = Samples::from([(1, one)]);
        // Series 2 has no record.
        assert!(!in_order(&two, &[at(1, 100, 1.0)]));
        // The time matches but the value does not.
        assert!(!in_order(&single, &[at(1, 100, 2.0)]));
        // Records of different series may come in any order.
        assert!(in_order(&two, &[at(2, 200, 1.0), at(1, 100, 1.0)]));
        // The signs of zero differ in their bits, though they are equal as floats.
        let zero = Samples::from([(1, vec![(100, 0.0_f64.to_bits())])]);
        assert!(!in_order(&zero, &[at(1, 100, -0.0)]));
        // The time and value match a sample of another series.
        assert!(!in_order(&single, &[at(2, 100, 1.0)]));
    }

    #[test]
    fn unsealed_records_decides_seal_marks_as_recovery_does() {
        let image = image_of(1);
        let mut log = WalHeader {
            flags: 0,
            created_ns: 0,
        }
        .encode()
        .to_vec();
        let sample = Sample {
            t_ns: 0,
            value: 1.0,
        };
        log.extend(encode_sample(SeriesId(1), sample, log.len() as u64).unwrap());
        let (mut begin, mut end) = (0, 0);
        for name in [b"g1.seg", b"g2.seg"] {
            let mark = SealMark::begin(image.len() as u64, crc32c(&image), name).unwrap();
            begin = log.len() as u64;
            log.extend(mark.encode(begin).unwrap());
            end = log.len();
            log.extend(mark.committed().encode(end as u64).unwrap());
        }
        let paths = [PathBuf::from("g1.seg"), PathBuf::from("g2.seg")];
        let images = [image.clone(), image];
        let replaced = CheckpointError::ReplacedSeal(paths[0].clone());
        assert_eq!(
            unsealed_records(&log, &paths, &images),
            Err(RestoreError::Checkpoint(replaced))
        );
        let later = unsealed_records(&log, &paths[1..], &images[1..]);
        assert_eq!(later, Ok(Vec::new()));
        let open = CheckpointError::OpenSeal { offset: begin };
        assert_eq!(
            unsealed_records(&log[..end], &paths[1..], &images[1..]),
            Err(RestoreError::Checkpoint(open))
        );
    }

    #[test]
    fn unsealed_records_refuses_a_damaged_header() {
        let mut log = WalHeader {
            flags: 0,
            created_ns: 0,
        }
        .encode()
        .to_vec();
        log[0] = !log[0];
        let sample = Sample {
            t_ns: 0,
            value: 1.0,
        };
        let offset = log.len() as u64;
        log.extend(encode_sample(SeriesId(1), sample, offset).unwrap());
        for damaged in [log.as_slice(), &[]] {
            let result = unsealed_records(damaged, &[], &[]);
            assert!(matches!(result, Err(RestoreError::Wal(_))), "{result:?}");
        }
    }
}
