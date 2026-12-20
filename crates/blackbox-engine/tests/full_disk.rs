#![cfg(unix)]

use blackbox_engine::seal::{seal, Destination, FileSeal, SealError, SealStorage};
use blackbox_segment::{blocks::decode_block, footer::SegmentView};
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

// One sample for series 3 at timestamp 29, with value 1.25.
const IMAGE: &[u8] = b"\
    \x42\x53\x45\x47\x01\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\
    \x1d\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x1d\x57\xda\xe6\
    \xa1\x12\x5b\xea\x03\x00\x00\x00\x01\x00\x00\x00\xa0\x00\x00\x00\
    \x40\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x1d\x3f\xf4\x00\x00\
    \x00\x00\x00\x00\x03\x00\x00\x00\x01\x00\x00\x00\x1d\x00\x00\x00\
    \x00\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\x20\x00\x00\x00\
    \x24\x00\x00\x00\x44\x00\x00\x00\x00\x00\x00\x00\xc5\xb2\x83\x79\
    \x47\x45\x53\x42";

const EXPECTED: [(u32, i64, u64); 1] = [(3, 29, 1.25f64.to_bits())];

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let path = std::env::temp_dir().join(format!(
            "blackbox-full-disk-{}-{}-{sequence}",
            std::process::id(),
            nonce.as_nanos()
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn acknowledge(path: &Path) {
    fs::write(
        path,
        WalHeader {
            flags: 0,
            created_ns: 0,
        }
        .encode(),
    )
    .unwrap();
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let mut file = LockedWal::lock(file).unwrap();
    WalAppender::open(&mut file)
        .unwrap()
        .append(
            SeriesId(EXPECTED[0].0),
            Sample {
                t_ns: EXPECTED[0].1,
                value: f64::from_bits(EXPECTED[0].2),
            },
        )
        .unwrap();
}

#[test]
fn disposable_fixture_keeps_the_original_image_bytes() {
    let fixture = Fixture::new();
    let path = fixture.0.join("original.seg");
    fs::write(&path, IMAGE).unwrap();
    assert_eq!(fs::read(&path).unwrap(), IMAGE);
}

#[test]
fn retains_the_original_log_bytes() {
    let fixture = Fixture::new();
    let wal = fixture.0.join("head.wal");
    acknowledge(&wal);
    let original = fs::read(&wal).unwrap();
    assert_eq!(fs::read(&wal).unwrap(), original);
}

struct QuotaWriter {
    file: fs::File,
    written: usize,
    limit: usize,
}

impl Write for QuotaWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.written >= self.limit {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let allowed = bytes.len().min(self.limit - self.written);
        let count = self.file.write(&bytes[..allowed])?;
        self.written += count;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[test]
fn quota_writer_stops_inside_the_block_body() {
    let fixture = Fixture::new();
    let path = fixture.0.join("7.seg.tmp");
    let mut writer = QuotaWriter {
        file: fs::File::create(&path).unwrap(),
        written: 0,
        limit: 40,
    };
    assert_eq!(writer.write(&IMAGE[..40]).unwrap(), 40);
    assert_eq!(
        writer.write(&IMAGE[40..]).unwrap_err().kind(),
        io::ErrorKind::StorageFull
    );
    writer.flush().unwrap();
    assert_eq!(fs::read(path).unwrap(), &IMAGE[..40]);
}

struct ExhaustingSeal {
    inner: FileSeal,
    staging: PathBuf,
    writer: Option<QuotaWriter>,
    limit: usize,
}

impl SealStorage for ExhaustingSeal {
    fn destination(&mut self, expected: &[u8]) -> io::Result<Destination> {
        self.inner.destination(expected)
    }

    fn temporary(&mut self) -> io::Result<&mut dyn Write> {
        self.inner.temporary()?;
        self.writer = Some(QuotaWriter {
            file: fs::OpenOptions::new().write(true).open(&self.staging)?,
            written: 0,
            limit: self.limit,
        });
        Ok(self.writer.as_mut().unwrap())
    }

    fn sync_file(&mut self) -> io::Result<()> {
        self.inner.sync_file()
    }

    fn rename(&mut self) -> io::Result<()> {
        self.inner.rename()
    }

    fn sync_directory(&mut self) -> io::Result<()> {
        self.inner.sync_directory()
    }
}

fn assert_bytes(label: &str, observed: &[u8], expected: &[u8]) {
    if observed == expected {
        return;
    }
    let mut n = 1;
    let max = observed.len().max(expected.len());
    while n < max && observed.get(..n) == expected.get(..n) {
        n += 1;
    }
    panic!(
        "{label}: smallest mismatch at {n}: observed {:?} expected {:?}",
        observed.get(..n.min(observed.len())),
        expected.get(..n.min(expected.len()))
    );
}

#[test]
fn exhausts_space_while_writing_segment_regions() {
    for (region, limit) in [
        ("block body", 40),
        ("directory metadata", 80),
        ("footer", 108),
    ] {
        let fixture = Fixture::new();
        let wal = fixture.0.join("head.wal");
        let destination = fixture.0.join("7.seg");
        acknowledge(&wal);
        let original = fs::read(&wal).unwrap();
        let mut storage = ExhaustingSeal {
            inner: FileSeal::new(destination.clone()),
            staging: destination.with_extension("seg.tmp"),
            writer: None,
            limit,
        };
        let result = seal(&mut storage, IMAGE, || panic!("retired {region}"));
        assert!(
            matches!(result, Err(SealError::Write(_))),
            "{region}: {result:?}"
        );
        assert!(!destination.exists(), "{region}");
        assert_bytes(region, &fs::read(&wal).unwrap(), &original);
        let staged = fs::read(destination.with_extension("seg.tmp")).unwrap();
        assert_bytes(region, &staged, &IMAGE[..limit]);
    }
}

fn read_segment(path: &Path) -> Vec<(u32, i64, u64)> {
    let image = fs::read(path).unwrap();
    let view = SegmentView::open(&image).unwrap();
    let mut history = Vec::new();
    for (entry, bytes) in view.blocks() {
        let block = decode_block(bytes).unwrap();
        history.extend(
            block
                .samples
                .into_iter()
                .map(|sample| (entry.series_id.0, sample.t_ns, sample.value.to_bits())),
        );
    }
    history
}

fn assert_history(observed: &[(u32, i64, u64)]) {
    if observed == EXPECTED {
        return;
    }
    let mut n = 1;
    let max = observed.len().max(EXPECTED.len());
    while n < max && observed.get(..n) == EXPECTED.get(..n) {
        n += 1;
    }
    panic!("smallest history mismatch at {n}: {observed:?}");
}

#[test]
fn unrestricted_publication_matches_the_independent_history() {
    let fixture = Fixture::new();
    let destination = fixture.0.join("7.seg");
    seal(&mut FileSeal::new(destination.clone()), IMAGE, || ()).unwrap();
    assert_history(&read_segment(&destination));
}

#[test]
fn retry_after_freeing_space_publishes_one_valid_segment() {
    for limit in [40, 80, 108] {
        let fixture = Fixture::new();
        let wal = fixture.0.join("head.wal");
        let destination = fixture.0.join("7.seg");
        acknowledge(&wal);
        let original = fs::read(&wal).unwrap();
        let mut storage = ExhaustingSeal {
            inner: FileSeal::new(destination.clone()),
            staging: destination.with_extension("seg.tmp"),
            writer: None,
            limit,
        };
        assert!(matches!(
            seal(&mut storage, IMAGE, || panic!("retired while full")),
            Err(SealError::Write(_))
        ));
        assert_bytes("wal", &fs::read(&wal).unwrap(), &original);

        seal(&mut FileSeal::new(destination.clone()), IMAGE, || ()).unwrap();
        let published: Vec<_> = fs::read_dir(&fixture.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("seg"))
            .collect();
        assert_eq!(published.as_slice(), [destination.as_path()]);
        assert_bytes("segment", &fs::read(&destination).unwrap(), IMAGE);
        assert_history(&read_segment(&destination));
        assert_bytes("wal", &fs::read(&wal).unwrap(), &original);
    }
}
