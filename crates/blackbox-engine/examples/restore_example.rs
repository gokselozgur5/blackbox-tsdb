//! Backup and restore walkthrough on disposable local directories.
//!
//! Record samples, seal them to a file, copy the sealed file to a second
//! directory and reopen from the copy. Run it with
//! `cargo run -p blackbox-engine --example restore_example`.

use blackbox_engine::{engine::Engine, head::Head};
use blackbox_segment::{blocks, directory::DirectoryEntry};
use blackbox_wal::{crc32c, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{error::Error, fs, path::Path, path::PathBuf, time::SystemTime};

type Outcome<T> = Result<T, Box<dyn Error>>;
const SERIES: SeriesId = SeriesId(1);

/// A fresh temporary directory, removed on drop.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new() -> Outcome<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
        let name = format!(
            "blackbox-restore-{}-{}-{id}",
            std::process::id(),
            nonce.as_nanos()
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Encodes one series as a single-block segment image.
fn image(samples: &[Sample]) -> Outcome<Vec<u8>> {
    let series_id = blocks::SeriesId(SERIES.0);
    let points: Vec<_> = samples
        .iter()
        .map(|&Sample { t_ns, value }| blocks::Sample { t_ns, value })
        .collect();
    let block = blocks::encode_block(series_id, &points).map_err(|e| format!("{e:?}"))?;
    let (min_t_ns, max_t_ns) = (points[0].t_ns, points[points.len() - 1].t_ns);
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend(min_t_ns.to_le_bytes());
    bytes.extend(max_t_ns.to_le_bytes());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let entry = DirectoryEntry {
        series_id,
        sample_count: points.len() as u32,
        min_t_ns,
        max_t_ns,
        offset: bytes.len() as u32,
        len: block.len() as u32,
    };
    bytes.extend(block);
    let index_offset = bytes.len() as u64;
    bytes.extend(entry.to_bytes());
    bytes.extend(index_offset.to_le_bytes());
    bytes.extend(crc32c(&entry.to_bytes()).to_le_bytes());
    bytes.extend(b"GESB");
    Ok(bytes)
}

fn empty_log() -> [u8; 16] {
    let (flags, created_ns) = (0, 0);
    WalHeader { flags, created_ns }.encode()
}

/// Appends through the log, then seals everything acknowledged into one file.
pub fn record(dir: &Path) -> Outcome<()> {
    let log = dir.join("head.wal");
    fs::write(&log, empty_log())?;
    let file = fs::OpenOptions::new().read(true).write(true).open(log)?;
    let mut file = LockedWal::lock(file)?;
    let mut wal = WalAppender::open(&mut file).map_err(|e| format!("{e:?}"))?;
    let engine = Engine::new(Head::new(1, 3));
    for (t_ns, value) in [(1, -0.0), (2, 1.0), (2, 4.0)] {
        engine.append(&mut wal, SERIES, Sample { t_ns, value })?;
    }
    let acknowledged = engine.snapshot()?.scan(SERIES, i64::MIN, i64::MAX)?;
    engine.seal_file(&dir.join("series.seg"), image(&acknowledged)?)?;
    Ok(())
}

/// Name and bytes of every file in a directory, sorted by name.
pub fn contents(dir: &Path) -> Outcome<Vec<(String, Vec<u8>)>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        files.push((name, fs::read(entry.path())?));
    }
    files.sort();
    Ok(files)
}

/// Copies the sealed files only; unsealed samples are not part of the backup.
pub fn back_up(from: &Path, to: &Path) -> Outcome<()> {
    for (name, bytes) in contents(from)? {
        if name.ends_with(".seg") {
            fs::write(to.join(name), bytes)?;
        }
    }
    Ok(())
}

/// Reopens the sealed files with an empty log and reads the series back.
///
/// Known limit: reopening does not register restored files, so retention never
/// expires them (issue #300).
pub fn restore(dir: &Path) -> Outcome<Vec<Sample>> {
    // Name order is publication order here because there is only one file.
    let images = contents(dir)?.into_iter().map(|(_, bytes)| bytes).collect();
    let engine =
        Engine::reopen(Head::new(1, 3), images, &empty_log()).map_err(|e| format!("{e:?}"))?;
    Ok(engine.snapshot()?.scan(SERIES, i64::MIN, i64::MAX)?)
}

fn main() -> Outcome<()> {
    let (original, copy) = (Scratch::new()?, Scratch::new()?);
    record(&original.0)?;
    let before = contents(&original.0)?;
    back_up(&original.0, &copy.0)?;
    let restored = restore(&copy.0)?;
    if contents(&original.0)? != before {
        return Err("the original recording changed".into());
    }
    println!("restored samples: {}", restored.len());
    for Sample { t_ns, value } in &restored {
        println!("t_ns={t_ns} value_bits={:#018x}", value.to_bits());
    }
    println!("summary: restored from a sealed copy, original unchanged");
    Ok(())
}
