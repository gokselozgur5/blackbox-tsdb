use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use blackbox_engine::checkpoint::{unsealed_records, CheckpointError};
use blackbox_engine::head::RestoreError;
use blackbox_engine::replaces::{self, Replaced};
use blackbox_engine::retired;
use blackbox_query::merge::merge;
use blackbox_segment::blocks::{Sample as BlockSample, SeriesId as BlockSeries};
use blackbox_segment::footer::SegmentError;
use blackbox_segment::prune::PruneError;
use blackbox_segment::views::IndexedSegmentView;
use blackbox_wal::{
    decode_record, MarkKind, Sample, SealMark, SeriesId, StorageError, WalFrame, WalRecord,
    WAL_HEADER_LEN,
};

/// The path, the image, the file identity, the replaced images and the retired
/// flag of one segment.
type Segment = (PathBuf, Vec<u8>, Identity, Vec<Replaced>, bool);

/// What tells apart two files that had the same name.
#[derive(PartialEq)]
pub(crate) struct Identity {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    node: (u64, u64),
}

impl Identity {
    pub(crate) fn of(metadata: &fs::Metadata) -> Self {
        // Writing to a pipe changes its length and time, but not which file it is.
        let file = metadata.is_file();
        Self {
            len: if file { metadata.len() } else { 0 },
            modified: metadata.modified().ok().filter(|_| file),
            #[cfg(unix)]
            node: (metadata.dev(), metadata.ino()),
        }
    }
}

/// A range stream could not be read or written.
#[derive(Debug)]
pub enum RangeError {
    ReversedBounds {
        start_ns: i64,
        end_ns: i64,
    },
    Io(io::Error),
    InvalidWal(StorageError),
    InvalidSegment(SegmentError),
    Range(PruneError),
    Output(io::Error),
    /// The seal of `name`, begun at `offset`, is unresolved; only recovery can decide it.
    OpenSeal {
        name: String,
        offset: u64,
    },
    /// The mark at `offset` does not close an open seal of the same image.
    UnmatchedMark {
        offset: u64,
    },
    /// The segment `name` holds a seal that was later retried under another name.
    ReplacedSeal {
        name: String,
    },
}

impl RangeError {
    /// Returns true when the output reader closed the pipe.
    pub fn is_broken_pipe(&self) -> bool {
        matches!(self, Self::Output(error) if error.kind() == io::ErrorKind::BrokenPipe)
    }
}

impl std::fmt::Display for RangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ReversedBounds { start_ns, end_ns } => {
                write!(f, "query start {start_ns} exceeds end {end_ns}")
            }
            Self::Io(error) | Self::Output(error) => std::fmt::Display::fmt(error, f),
            Self::InvalidWal(error) => write!(f, "{error:?}"),
            Self::InvalidSegment(error) => std::fmt::Display::fmt(error, f),
            Self::Range(error) => std::fmt::Display::fmt(error, f),
            Self::OpenSeal { name, offset } => {
                write!(f, "unresolved seal of {name} at offset {offset}")
            }
            Self::UnmatchedMark { offset } => {
                write!(f, "seal mark at offset {offset} closes no open seal")
            }
            Self::ReplacedSeal { name } => {
                write!(f, "segment {name} was sealed again under another name")
            }
        }
    }
}

pub(crate) fn write_row(
    out: &mut impl Write,
    series: u32,
    t_ns: i64,
    value: f64,
) -> Result<(), RangeError> {
    let mut bytes = [0; 20];
    bytes[..4].copy_from_slice(&series.to_le_bytes());
    bytes[4..12].copy_from_slice(&t_ns.to_le_bytes());
    bytes[12..].copy_from_slice(&value.to_bits().to_le_bytes());
    out.write_all(&bytes).map_err(RangeError::Output)
}

/// Returns the samples of the log that no committed seal covers.
///
/// The images are lent to the engine and are back in `segments` on return.
fn load_head(
    bytes: &[u8],
    segments: &mut [Segment],
) -> Result<Vec<(SeriesId, Sample)>, RangeError> {
    let paths: Vec<PathBuf> = segments.iter().map(|(path, ..)| path.clone()).collect();
    let images: Vec<Vec<u8>> = segments
        .iter_mut()
        .map(|(_, image, ..)| std::mem::take(image))
        .collect();
    let samples = unsealed_records(bytes, &paths, &images);
    for ((_, image, ..), taken) in segments.iter_mut().zip(images) {
        *image = taken;
    }
    samples.map_err(|error| head_error(bytes, error))
}

fn head_error(bytes: &[u8], error: RestoreError) -> RangeError {
    let other = |found: String| RangeError::Io(io::Error::other(found));
    match error {
        RestoreError::Wal(error) => RangeError::InvalidWal(error),
        RestoreError::Checkpoint(CheckpointError::UnmatchedMark { offset }) => {
            RangeError::UnmatchedMark { offset }
        }
        RestoreError::Checkpoint(CheckpointError::OpenSeal { offset }) => {
            match decode_record(&bytes[offset as usize..], offset) {
                Ok((WalRecord::Mark(mark), _)) => RangeError::OpenSeal {
                    name: mark.name().to_owned(),
                    offset,
                },
                found => other(format!("{found:?}")),
            }
        }
        RestoreError::Checkpoint(CheckpointError::ReplacedSeal(path)) => {
            let name = path.file_name().unwrap_or(path.as_os_str());
            let name = name.to_string_lossy().into_owned();
            RangeError::ReplacedSeal { name }
        }
        error => other(format!("{error:?}")),
    }
}

/// Reads one segment and takes the identity of the file that was opened.
pub(crate) fn read_segment(path: &Path) -> io::Result<(Vec<u8>, Identity)> {
    let mut file = fs::File::open(path)?;
    let identity = Identity::of(&file.metadata()?);
    let mut image = Vec::new();
    file.read_to_end(&mut image)?;
    Ok((image, identity))
}

/// Returns true if `path` was not found and no dangling link has that name now.
///
/// A writer may put a name back before this looks, so any entry that is not a
/// link also counts as one that was gone. The name can come back between two
/// lookups, so it is read once and the target of a link is checked instead.
pub(crate) fn is_gone(path: &Path, error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
        && fs::read_link(path).map_or(true, |target| {
            fs::metadata(path.with_file_name(target)).is_ok()
        })
}

/// Lists the segments of `dir` once, sorted by path, each with its file identity.
pub(crate) fn list_once(dir: &Path) -> Result<Vec<(PathBuf, Identity)>, RangeError> {
    'list: loop {
        let mut listed = Vec::new();
        for entry in fs::read_dir(dir).map_err(RangeError::Io)? {
            let path = entry.map_err(RangeError::Io)?.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("seg") {
                continue;
            }
            match fs::metadata(&path) {
                Ok(now) => listed.push((path, Identity::of(&now))),
                Err(error) if is_gone(&path, &error) => continue 'list,
                // A path that still exists, such as a dangling link, is an error.
                Err(error) => return Err(RangeError::Io(error)),
            }
        }
        listed.sort_by(|a, b| a.0.cmp(&b.0));
        return Ok(listed);
    }
}

/// Returns true if every entry of `first` is in `second` with an equal identity.
/// Both are sorted by path. Names that are only in `second` are allowed.
pub(crate) fn holds_all(first: &[(PathBuf, Identity)], second: &[(PathBuf, Identity)]) -> bool {
    let mut rest = second.iter();
    first
        .iter()
        .all(|entry| rest.find(|(name, _)| *name >= entry.0) == Some(entry))
}

/// Reads every segment of `dir`, sorted by path.
///
/// A published segment does not change, so an image in `known`, which is sorted
/// by path, is taken over only if the path still names the same file.
/// The directory is listed again if a listed file is removed or replaced before
/// it is read.
///
/// One listing can hold a new file under a reused name and miss the segment that
/// was merged under another name, so a listing is used only if it keeps every
/// entry of the one before it, which for the first pass is `listed`. New names
/// alone cause no new round. A segment that is published, merged and removed
/// between or during two listings is in neither of them and is not detected.
/// The replaces list and the retired marker of an image are read with the image
/// and kept with it.
fn load_segments(
    dir: &Path,
    mut known: Vec<Segment>,
    listed: &mut Vec<(PathBuf, Identity)>,
) -> Result<Vec<Segment>, RangeError> {
    loop {
        let first = std::mem::replace(listed, list_once(dir)?);
        if !holds_all(&first, listed) {
            continue;
        }
        let mut fresh = Vec::new();
        let mut changed = false;
        for (path, identity) in listed.iter() {
            if let Ok(index) = known.binary_search_by(|(name, ..)| name.cmp(path)) {
                if *identity == known[index].2 {
                    continue;
                }
                known.remove(index);
            }
            match read_segment(path) {
                Ok((image, found)) if found == *identity => {
                    let replaced = replaces::read(path, &image).map_err(RangeError::Io)?;
                    let retired = retired::is_retired(path, &image).map_err(RangeError::Io)?;
                    // A list and a marker are removed only after their segment, so a
                    // segment that is still in place here proves that both were seen.
                    if !still_in_place(path, identity)? {
                        changed = true;
                        break;
                    }
                    fresh.push((path.clone(), image, found, replaced, retired));
                }
                // Another file now has the name, so the listing is out of date.
                Ok(_) => {
                    changed = true;
                    break;
                }
                Err(error) if is_gone(path, &error) => {
                    changed = true;
                    break;
                }
                Err(error) => return Err(RangeError::Io(error)),
            }
        }
        known.extend(fresh);
        known.sort_by(|a, b| a.0.cmp(&b.0));
        if !changed {
            known.retain(|(path, ..)| listed.binary_search_by(|(name, _)| name.cmp(path)).is_ok());
            drop_replaced(&mut known);
            return Ok(known);
        }
    }
}

/// Returns true if `path` still names the file with this identity.
fn still_in_place(path: &Path, identity: &Identity) -> Result<bool, RangeError> {
    match fs::metadata(path) {
        Ok(now) => Ok(Identity::of(&now) == *identity),
        Err(error) if is_gone(path, &error) => Ok(false),
        Err(error) => Err(RangeError::Io(error)),
    }
}

/// Drops the images that a compaction output among `segments` stands for.
fn drop_replaced(segments: &mut Vec<Segment>) {
    let replaced: Vec<Replaced> = segments.iter().flat_map(|s| s.3.clone()).collect();
    if !replaced.is_empty() {
        segments.retain(|(path, image, ..)| !replaced.contains(&Replaced::new(path, image)));
    }
}

/// Drops the images that retention retired. Their files still count for the
/// seal marks of the log, so call this after the log was matched with them.
fn drop_retired(segments: &mut Vec<Segment>) -> Result<(), RangeError> {
    let mut failure = None;
    // The flag covers a marker that is gone now, the lookup one that is new.
    segments.retain(|(path, image, _, _, flagged)| {
        !flagged
            && match retired::is_retired(path, image) {
                Ok(retired) => !retired,
                Err(error) => {
                    failure.get_or_insert(error);
                    true
                }
            }
    });
    failure.map_or(Ok(()), |error| Err(RangeError::Io(error)))
}

/// Returns the log bytes, or `None` for a log that is missing or has no header yet.
fn read_log(path: &Path) -> Result<Option<Vec<u8>>, RangeError> {
    if !path.exists() {
        return Ok(None);
    }
    let log = fs::read(path).map_err(RangeError::Io)?;
    Ok((!log.is_empty()).then_some(log))
}

fn has_mark_after(log: &[u8], mut offset: usize) -> bool {
    while let Some(rest) = log.get(offset..) {
        match decode_record(rest, offset as u64) {
            Ok((WalRecord::Mark(_), _)) => return true,
            Ok((_, consumed)) => offset += consumed,
            // The end of the log, or a record that is still being written.
            Err(_) => break,
        }
    }
    false
}

/// Returns where to cut `log[..end]` so that no seal is open in it, or `None`
/// if that cut would drop a sample or leave an older seal open.
fn consistent_cut(log: &[u8], end: usize) -> Option<usize> {
    let (mut offset, mut open) = (WAL_HEADER_LEN, None);
    while offset < end {
        let (record, consumed) = decode_record(&log[offset..end], offset as u64).ok()?;
        match record {
            // The flags tell of an older open seal and of a sample after the mark.
            WalRecord::Mark(mark) if mark.kind() == MarkKind::Begin => {
                open = Some((offset, open.is_some(), false));
            }
            WalRecord::Mark(_) => open = None,
            WalRecord::Sample(..) => open = open.map(|(at, older, _)| (at, older, true)),
        }
        offset += consumed;
    }
    match open {
        Some((at, false, false)) => Some(at),
        Some(_) => None,
        None => Some(end),
    }
}

/// Returns where to cut `first` and the segments sealed after that cut, or `None`
/// if the marks do not explain every segment.
fn earlier_store(
    first: &[u8],
    later: &[u8],
    segments: &[Segment],
) -> Option<(usize, Vec<PathBuf>)> {
    let end = complete_len(first);
    later.get(..end).filter(|head| *head == &first[..end])?;
    let cut = consistent_cut(first, end)?;
    let mut marks: HashMap<String, (bool, Vec<SealMark>)> = HashMap::new();
    let mut offset = WAL_HEADER_LEN;
    while let Some(rest) = later.get(offset..) {
        let Ok((record, consumed)) = decode_record(rest, offset as u64) else {
            break;
        };
        if let WalRecord::Mark(mark) = record {
            if mark.kind() == MarkKind::Begin {
                let after = offset >= cut;
                let named = marks.entry(mark.name().to_owned());
                let named = named.or_insert((after, Vec::new()));
                (named.0 == after).then(|| named.1.push(mark))?;
            }
        }
        offset += consumed;
    }
    let mut dropped = Vec::new();
    for (path, image, ..) in segments {
        let (after, named) = marks.get(path.file_name()?.to_str()?)?;
        let same = named.iter().any(|mark| mark.names_image(image));
        same.then_some(())?;
        if *after {
            dropped.push(path.clone());
        }
    }
    Some((cut, dropped))
}

/// Reads the segments and a log that describes exactly them.
///
/// A begin mark is durable before its segment is published, so the first copy of
/// the log stands if no mark follows its end, or an `earlier_store` is found.
fn load_store(dir: &Path) -> Result<(Vec<Segment>, Option<Vec<u8>>), RangeError> {
    let path = dir.join("ingest.wal");
    let mut segments = Vec::new();
    // Taken before the log is read, so that a pass lists the directory only once.
    let mut listed = list_once(dir)?;
    loop {
        let log = read_log(&path)?;
        segments = load_segments(dir, segments, &mut listed)?;
        let Some(later) = read_log(&path)? else {
            return Ok((segments, log));
        };
        match log {
            None if !has_mark_after(&later, WAL_HEADER_LEN) => return Ok((segments, None)),
            None => {}
            Some(mut first) => {
                if has_mark_after(&later, complete_len(&first)) {
                    if let Some((cut, dropped)) = earlier_store(&first, &later, &segments) {
                        first.truncate(cut);
                        segments.retain(|(path, ..)| !dropped.contains(path));
                        return Ok((segments, Some(first)));
                    }
                }
                if let Some(log) = settled_log(first, &later) {
                    return Ok((segments, Some(log)));
                }
            }
        }
    }
}

/// Returns where an unfinished last record starts, or the log length if there is none.
///
/// Only a record that is cut short gives a frame a bounds error.
fn complete_len(log: &[u8]) -> usize {
    let mut offset = WAL_HEADER_LEN;
    while offset < log.len() {
        match WalFrame::decode(&log[offset..], offset as u64) {
            Ok((_, consumed)) => offset += consumed,
            Err(StorageError::BoundsViolation { .. }) => return offset,
            Err(_) => break,
        }
    }
    log.len()
}

/// Returns the usable part of the first copy of the log, or `None` to read again.
///
/// A record that was cut short in the first copy and is complete in the later one
/// was still being written, so the first copy ends before it.
/// The same bytes twice are a damaged tail, which the head loader reports.
fn settled_log(mut first: Vec<u8>, later: &[u8]) -> Option<Vec<u8>> {
    let end = complete_len(&first);
    if has_mark_after(later, end) {
        return None;
    }
    if end < first.len() && later.len() > first.len() {
        decode_record(&later[end..], end as u64).ok()?;
        first.truncate(end);
    }
    Some(first)
}

fn channel_cursors(
    series: SeriesId,
    segments: &[Segment],
    head: &[(SeriesId, Sample)],
    start_ns: i64,
    end_ns: i64,
) -> Result<Vec<Vec<BlockSample>>, RangeError> {
    let mut cursors = Vec::new();
    for (_, image, ..) in segments {
        let view = IndexedSegmentView::open(image).map_err(RangeError::InvalidSegment)?;
        let scan = view
            .scan_series(BlockSeries(series.0), start_ns, end_ns)
            .map_err(RangeError::Range)?;
        let mut samples = Vec::new();
        for sample in scan {
            samples.push(sample.map_err(RangeError::InvalidSegment)?);
        }
        cursors.push(samples);
    }
    let mut samples = Vec::new();
    for &(id, sample) in head {
        if id == series && sample.t_ns >= start_ns && sample.t_ns <= end_ns {
            samples.push(BlockSample {
                t_ns: sample.t_ns,
                value: sample.value,
            });
        }
    }
    cursors.push(samples);
    Ok(cursors)
}

/// Stream selected channels in replay order for an inclusive timestamp range.
pub fn stream_range(
    dir: &Path,
    start_ns: i64,
    end_ns: i64,
    channels: &[SeriesId],
    mut out: impl Write,
) -> Result<(), RangeError> {
    if start_ns > end_ns {
        return Err(RangeError::ReversedBounds { start_ns, end_ns });
    }
    let (mut segments, log) = load_store(dir)?;
    let head = match &log {
        Some(bytes) => load_head(bytes, &mut segments)?,
        None => Vec::new(),
    };
    drop_retired(&mut segments)?;
    let mut sources = Vec::new();
    for &series in channels {
        for samples in channel_cursors(series, &segments, &head, start_ns, end_ns)? {
            sources.push((
                BlockSeries(series.0),
                samples.into_iter().map(Ok::<_, RangeError>),
            ));
        }
    }
    let merged = merge(sources)?;
    for item in merged {
        let (series, sample) = item?;
        write_row(&mut out, series.0, sample.t_ns, sample.value)?;
    }
    out.flush().map_err(RangeError::Output)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use blackbox_wal::WalHeader;

    fn listing(entries: &[(&str, u64)]) -> Vec<(PathBuf, Identity)> {
        let entry = |&(name, len): &(&str, u64)| {
            let identity = Identity {
                len,
                modified: None,
                #[cfg(unix)]
                node: (1, 1),
            };
            (PathBuf::from(name), identity)
        };
        entries.iter().map(entry).collect()
    }

    #[test]
    fn a_listing_stands_only_if_no_listed_segment_changed() {
        let first = listing(&[("a", 1), ("b", 1)]);
        let stands = |second| holds_all(&first, &listing(second));
        assert!(stands(&[("a", 1), ("b", 1), ("c", 1)]));
        assert!(!stands(&[("c", 1)]));
        assert!(!stands(&[("a", 1), ("b", 2), ("c", 1)]));
        assert!(stands(&[("0", 1), ("a", 1), ("aa", 1), ("b", 1)]));
        assert!(!stands(&[("a", 1)]));
        assert!(!stands(&[]));
    }

    #[test]
    fn a_name_is_gone_unless_a_dangling_link_holds_it() {
        use io::ErrorKind::{NotFound, PermissionDenied};
        let dir = std::env::temp_dir().join(format!("blackbox-is-gone-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (missing, file) = (dir.join("missing.seg"), dir.join("file.seg"));
        fs::write(&file, b"x").unwrap();
        let gone = |path: &Path, kind: io::ErrorKind| is_gone(path, &kind.into());
        assert!(gone(&missing, NotFound), "no such name");
        assert!(gone(&file, NotFound), "a file that is back");
        #[cfg(unix)]
        {
            let link = dir.join("link.seg");
            std::os::unix::fs::symlink(&missing, &link).unwrap();
            assert!(!gone(&link, NotFound), "a dangling link");
            let live = dir.join("live.seg");
            std::os::unix::fs::symlink(&file, &live).unwrap();
            assert!(gone(&live, NotFound), "a link that is back");
            assert!(!gone(&live, PermissionDenied), "another error on a link");
            let rel = dir.join("rel.seg");
            std::os::unix::fs::symlink("file.seg", &rel).unwrap();
            assert!(gone(&rel, NotFound), "a relative link that is back");
        }
        assert!(!gone(&file, PermissionDenied), "another error");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_put_back_at_any_moment_counts_as_gone() {
        let dir = std::env::temp_dir().join(format!("blackbox-link-back-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (file, link, aside) = (dir.join("file"), dir.join("b.seg"), dir.join("b.x"));
        fs::write(&file, b"").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let mut refused = 0;
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                for _ in 0..2_000 {
                    fs::rename(&link, &aside).unwrap();
                    fs::rename(&aside, &link).unwrap();
                }
            });
            while !writer.is_finished() {
                if let Err(error) = fs::metadata(&link) {
                    refused += u32::from(!is_gone(&link, &error));
                }
            }
        });
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(refused, 0, "the link always leads to a file");
    }

    #[test]
    fn a_record_that_is_still_being_written_is_left_out() {
        let header = WalHeader {
            flags: 0,
            created_ns: 1,
        };
        let mut log = header.encode().to_vec();
        for t_ns in [1, 2] {
            let frame = WalFrame {
                series: SeriesId(1),
                t_ns,
                payload: &[0; 8],
            };
            log.extend(frame.encode(log.len() as u64).unwrap());
        }
        let torn = log[..52].to_vec();
        assert_eq!(log.len(), 68);
        assert_eq!(settled_log(torn.clone(), &log), Some(log[..42].to_vec()));
        assert_eq!(settled_log(torn.clone(), &torn), Some(torn.clone()));
        assert_eq!(settled_log(torn.clone(), &log[..60]), None);
        assert_eq!(settled_log(log.clone(), &log), Some(log.clone()));
        let mark = SealMark::begin(1, 7, b"g1.seg").unwrap();
        let mut marked = log[..42].to_vec();
        marked.extend(mark.encode(42).unwrap());
        assert_eq!(settled_log(marked[..52].to_vec(), &marked), None);
        // A complete record that cannot be read is damage, even if the log grows.
        let frame = WalFrame {
            series: SeriesId(1),
            t_ns: 3,
            payload: &[0; 4],
        };
        let mut bad = log[..42].to_vec();
        bad.extend(frame.encode(42).unwrap());
        let grown = [&bad[..], &log[42..]].concat();
        assert_eq!(settled_log(bad.clone(), &grown), Some(bad));
    }

    #[test]
    fn an_earlier_store_holds_only_segments_that_the_marks_explain() {
        let seal =
            |name: &str| SealMark::begin(2, blackbox_wal::crc32c(b"ok"), name.as_bytes()).unwrap();
        let segment = |name: &str| {
            (
                name.into(),
                b"ok".to_vec(),
                listing(&[(name, 2)]).remove(0).1,
                Vec::new(),
                false,
            )
        };
        let push =
            |log: &[u8], mark: SealMark| [log, &mark.encode(log.len() as u64).unwrap()].concat();
        let sealed = |log: &[u8], name| push(&push(log, seal(name)), seal(name).committed());
        let sample = |log: &[u8], t_ns| {
            let (series, payload) = (SeriesId(1), &[0; 8][..]);
            let frame = WalFrame {
                series,
                t_ns,
                payload,
            };
            [log, &frame.encode(log.len() as u64).unwrap()].concat()
        };
        let (flags, created_ns) = (0, 1);
        let header = WalHeader { flags, created_ns }.encode();
        let first = sample(&sealed(&sample(&header, 1), "g1.seg"), 2);
        let later = sealed(&first, "g2.seg");
        let end = first.len();
        let both = [segment("g1.seg"), segment("g2.seg")];
        let found = |cut, names: &[&str]| Some((cut, names.iter().map(PathBuf::from).collect()));
        assert_eq!(
            earlier_store(&first, &later, &both),
            found(end, &["g2.seg"])
        );
        assert_eq!(earlier_store(&first, &later, &both[..1]), found(end, &[]));
        let unmarked = [segment("g1.seg"), segment("c.seg")];
        assert_eq!(earlier_store(&first, &later, &unmarked), None);
        let again = sealed(&later, "g1.seg");
        assert_eq!(earlier_store(&first, &again, &both), None);
        let open = push(&first, seal("g2.seg"));
        assert_eq!(earlier_store(&open, &later, &both), found(end, &["g2.seg"]));
        let torn = sample(&open, 3);
        assert_eq!(earlier_store(&torn, &torn, &both), None);
        // Another image under a marked name is not the segment that was sealed.
        let mut replaced = segment("g1.seg");
        replaced.1 = b"no".to_vec();
        assert_eq!(earlier_store(&first, &later, &[replaced]), None);
        // A cut at the last open seal would leave the one before it open.
        let retried = push(&push(&first, seal("a.seg")), seal("b.seg"));
        let closed = push(&retried, seal("b.seg").committed());
        assert_eq!(earlier_store(&retried, &closed, &both[..1]), None);
    }
}
