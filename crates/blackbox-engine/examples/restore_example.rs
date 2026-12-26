//! Records a few samples and seals them into a file in a scratch directory.

use blackbox_segment::{blocks, directory::DirectoryEntry};
use blackbox_wal::{crc32c, Sample, SeriesId};
use std::{error::Error, fs, path::PathBuf, time::SystemTime};

type Outcome<T> = Result<T, Box<dyn Error>>;
const SERIES: SeriesId = SeriesId(1);

/// A fresh temporary directory, removed on drop.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new() -> Outcome<Self> {
        let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
        let name = format!(
            "blackbox-restore-{}-{}",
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

fn main() -> Outcome<()> {
    Scratch::new()?;
    Ok(())
}
