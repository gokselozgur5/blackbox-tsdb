use blackbox_segment::{blocks, directory::DirectoryEntry, footer::SegmentView};
use blackbox_wal::{crc32c, WalHeader, WAL_HEADER_LEN};
use std::{fs, path::PathBuf};

/// A segment image holding one sample of series 1 at each time.
fn image(times: &[i64]) -> Vec<u8> {
    let series_id = blocks::SeriesId(1);
    let samples = times
        .iter()
        .map(|&t_ns| blocks::Sample { t_ns, value: 1.0 });
    let block = blocks::encode_block(series_id, &samples.collect::<Vec<_>>()).unwrap();
    let (min_t_ns, max_t_ns) = (times[0], times[times.len() - 1]);
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend(min_t_ns.to_le_bytes());
    bytes.extend(max_t_ns.to_le_bytes());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let (offset, len) = (bytes.len() as u32, block.len() as u32);
    let entry = DirectoryEntry {
        series_id,
        sample_count: times.len() as u32,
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
fn the_built_image_is_a_readable_segment() {
    let image = image(&[100, 101]);
    let segment = SegmentView::open(&image).unwrap();
    assert_eq!(segment.directory().entries()[0].sample_count, 2);
}

/// A disposable directory with an empty log.
struct Store(PathBuf);

impl Store {
    fn new(name: &str) -> Self {
        let dir = format!("blackbox-checkpoint-{}-{name}", std::process::id());
        let store = Self(std::env::temp_dir().join(dir));
        fs::create_dir(&store.0).unwrap();
        let (flags, created_ns) = (0, 0);
        let header = WalHeader { flags, created_ns };
        fs::write(store.file("log.wal"), header.encode()).unwrap();
        store
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_new_store_holds_only_a_log_header() {
    let store = Store::new("header");
    let log = fs::read(store.file("log.wal")).unwrap();
    assert_eq!(log.len(), WAL_HEADER_LEN);
}
