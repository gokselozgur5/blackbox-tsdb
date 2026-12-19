#![cfg(unix)]
use blackbox_engine::seal::{seal, Destination, FileSeal, SealError, SealStorage};
use blackbox_wal::{decode_sample, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

const IMAGE: &[u8] = b"\
    \x42\x53\x45\x47\x01\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\
    \x1d\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x1d\x57\xda\xe6\
    \xa1\x12\x5b\xea\x03\x00\x00\x00\x01\x00\x00\x00\xa0\x00\x00\x00\
    \x40\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x1d\x3f\xf4\x00\x00\
    \x00\x00\x00\x00\x03\x00\x00\x00\x01\x00\x00\x00\x1d\x00\x00\x00\
    \x00\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\x20\x00\x00\x00\
    \x24\x00\x00\x00\x44\x00\x00\x00\x00\x00\x00\x00\xc5\xb2\x83\x79\
    \x47\x45\x53\x42";

const PREVIOUS_IMAGE: &[u8] = b"\
    \x42\x53\x45\x47\x01\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\
    \x1d\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x1d\x57\xda\xe6\
    \xf5\xc4\x96\xef\x03\x00\x00\x00\x01\x00\x00\x00\xa0\x00\x00\x00\
    \x40\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x1d\x40\x04\x00\x00\
    \x00\x00\x00\x00\x03\x00\x00\x00\x01\x00\x00\x00\x1d\x00\x00\x00\
    \x00\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\x20\x00\x00\x00\
    \x24\x00\x00\x00\x44\x00\x00\x00\x00\x00\x00\x00\xc5\xb2\x83\x79\
    \x47\x45\x53\x42";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let path = std::env::temp_dir().join(format!(
            "blackbox-restart-{}-{}-{sequence}",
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

#[test]
fn identical_publication_removes_only_its_reserved_staging_file() {
    let fixture = Fixture::new();
    let destination = fixture.0.join("current.seg");
    let orphan = destination.with_extension("seg.tmp");
    let other = fixture.0.join("previous.seg");
    let other_staging = other.with_extension("seg.tmp");
    seal(&mut FileSeal::new(other.clone()), IMAGE, || ()).unwrap();
    fs::write(&other_staging, &IMAGE[..5]).unwrap();
    seal(&mut FileSeal::new(destination.clone()), IMAGE, || ()).unwrap();
    fs::write(&orphan, &IMAGE[..5]).unwrap();
    seal(&mut FileSeal::new(destination.clone()), IMAGE, || ()).unwrap();
    assert_eq!(fs::read(destination).unwrap(), IMAGE);
    assert!(!orphan.exists());
    assert_eq!(fs::read(other).unwrap(), IMAGE);
    assert_eq!(fs::read(other_staging).unwrap(), &IMAGE[..5]);
}

const PREVIOUS: (u32, i64, u64) = (3, 29, 2.5f64.to_bits());
const SEALED: (u32, i64, u64) = (3, 29, 1.25f64.to_bits());
const TAIL: [(u32, i64, u64); 2] = [(3, 29, (-0.0f64).to_bits()); 2];

fn acknowledge(path: &Path, history: &[(u32, i64, u64)]) {
    const HEADER: WalHeader = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    fs::write(path, HEADER.encode()).unwrap();
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let mut file = LockedWal::lock(file).unwrap();
    let mut writer = WalAppender::open(&mut file).unwrap();
    for &(series, t_ns, bits) in history {
        let value = f64::from_bits(bits);
        writer
            .append(SeriesId(series), Sample { t_ns, value })
            .unwrap();
    }
}

fn read_wal(path: &Path) -> Vec<(u32, i64, u64)> {
    let bytes = fs::read(path).unwrap();
    WalHeader::decode(&bytes).unwrap();
    let mut offset = blackbox_wal::WAL_HEADER_LEN;
    let mut history = Vec::new();
    while offset < bytes.len() {
        let (series, sample, size) = decode_sample(&bytes[offset..], offset as u64).unwrap();
        history.push((series.0, sample.t_ns, sample.value.to_bits()));
        offset += size;
    }
    history
}

#[test]
fn reopening_the_wal_preserves_duplicate_acknowledgements() {
    let fixture = Fixture::new();
    let wal = fixture.0.join("tail.wal");
    let expected = [SEALED, TAIL[0], TAIL[1]];
    acknowledge(&wal, &expected);
    assert_eq!(read_wal(&wal), expected);
}

fn read_segment(path: &Path) -> Vec<(u32, i64, u64)> {
    use blackbox_segment::{blocks::decode_block, footer::SegmentView};

    let image = fs::read(path).unwrap();
    let view = SegmentView::open(&image).unwrap();
    let mut history = Vec::new();
    for (entry, bytes) in view.blocks() {
        let block = decode_block(bytes).unwrap();
        assert_eq!(block.header.series_id, entry.series_id);
        history.extend(
            block
                .samples
                .into_iter()
                .map(|sample| (entry.series_id.0, sample.t_ns, sample.value.to_bits())),
        );
    }
    history
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    Write,
    FileSync,
    Rename,
    DirectorySync,
    SourceRetirement,
}

struct InterruptedSeal(FileSeal, Cut);

impl SealStorage for InterruptedSeal {
    fn destination(&mut self, image: &[u8]) -> io::Result<Destination> {
        self.0.destination(image)
    }

    fn temporary(&mut self) -> io::Result<&mut dyn Write> {
        let staging = self.0.temporary()?;
        if self.1 == Cut::Write {
            staging.write_all(&IMAGE[..5])?;
            return Err(io::Error::other("interrupted during staging write"));
        }
        Ok(staging)
    }

    fn sync_file(&mut self) -> io::Result<()> {
        if self.1 == Cut::FileSync {
            return Err(io::Error::other("interrupted before file sync"));
        }
        self.0.sync_file()
    }

    fn rename(&mut self) -> io::Result<()> {
        if self.1 == Cut::Rename {
            return Err(io::Error::other("interrupted before rename"));
        }
        self.0.rename()
    }

    fn sync_directory(&mut self) -> io::Result<()> {
        if self.1 == Cut::DirectorySync {
            return Err(io::Error::other("interrupted before directory sync"));
        }
        self.0.sync_directory()
    }
}

#[test]
fn restarts_after_each_seal_interruption() {
    for cut in [
        Cut::Write,
        Cut::FileSync,
        Cut::Rename,
        Cut::DirectorySync,
        Cut::SourceRetirement,
    ] {
        check_restart(cut);
    }
}

fn check_restart(cut: Cut) {
    eprintln!("seal interruption: {cut:?}");
    let fixture = Fixture::new();
    let previous = fixture.0.join("previous.seg");
    let current = fixture.0.join("current.seg");
    let source = fixture.0.join("current.wal");
    let tail = fixture.0.join("tail.wal");

    seal(&mut FileSeal::new(previous.clone()), PREVIOUS_IMAGE, || ()).unwrap();
    acknowledge(&source, &[SEALED]);
    acknowledge(&tail, &TAIL);
    let staging = current.with_extension("seg.tmp");
    let result = seal(
        &mut InterruptedSeal(FileSeal::new(current.clone()), cut),
        IMAGE,
        || {
            assert_eq!(cut, Cut::SourceRetirement, "retired before publication");
            Err::<(), _>(io::ErrorKind::Interrupted)
        },
    );
    assert!(
        matches!(
            (cut, &result),
            (Cut::Write, Err(SealError::Write(_)))
                | (Cut::FileSync, Err(SealError::FileSync(_)))
                | (Cut::Rename, Err(SealError::Rename(_)))
                | (Cut::DirectorySync, Err(SealError::DirectorySync(_)))
                | (Cut::SourceRetirement, Ok(Err(io::ErrorKind::Interrupted)))
        ),
        "{cut:?}: {result:?}"
    );
    if matches!(cut, Cut::DirectorySync | Cut::SourceRetirement) {
        assert_eq!(read_segment(&current), [SEALED]);
        assert!(!staging.exists());
    } else {
        assert!(!current.exists());
        let expected_staging = if cut == Cut::Write {
            &IMAGE[..5]
        } else {
            IMAGE
        };
        assert_eq!(fs::read(&staging).unwrap(), expected_staging);
    }
    assert_eq!(read_wal(&source), [SEALED]);

    for reopen in 1..=2 {
        seal(&mut FileSeal::new(current.clone()), IMAGE, || {
            let retirement = fs::remove_file(&source);
            if reopen == 1 {
                return retirement;
            }
            match retirement {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                result => {
                    panic!("expected an already retired source on reopen {reopen}: {result:?}")
                }
            }
        })
        .unwrap()
        .unwrap();
        assert!(!source.exists(), "reopen {reopen}");
        assert!(!staging.exists(), "reopen {reopen}");
        assert_eq!(
            read_segment(&previous),
            [PREVIOUS],
            "previous segment on reopen {reopen}"
        );
        assert_eq!(
            read_segment(&current),
            [SEALED],
            "current segment on reopen {reopen}"
        );
        assert_eq!(read_wal(&tail), TAIL, "tail WAL on reopen {reopen}");
    }
}
