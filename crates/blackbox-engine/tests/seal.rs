use blackbox_engine::seal::{seal, Destination, FileSeal, SealError, SealStorage};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        Self::with_nonce(SystemTime::now().duration_since(UNIX_EPOCH).unwrap())
    }

    fn with_nonce(nonce: Duration) -> Self {
        static NEXT_SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "blackbox-seal-{}-{}-{sequence}",
            std::process::id(),
            nonce.as_nanos()
        ));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn fixtures_with_the_same_nonce_have_independent_directories() {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let first = Fixture::with_nonce(nonce);
    let second = Fixture::with_nonce(nonce);
    assert_ne!(first.0, second.0);

    let first_path = first.0.clone();
    let second_file = second.0.join("sample");
    fs::write(&second_file, IMAGE).unwrap();
    drop(first);

    assert!(!first_path.exists());
    assert_eq!(fs::read(second_file).unwrap(), IMAGE);
}

#[cfg(unix)]
#[test]
fn restarts_after_an_incomplete_temporary_write() {
    let fixture = Fixture::new();
    let destination = fixture.0.join("7.seg");
    fs::write(destination.with_extension("seg.tmp"), &IMAGE[..5]).unwrap();

    seal(&mut FileSeal::new(destination.clone()), IMAGE, || ()).unwrap();

    assert_eq!(fs::read(destination).unwrap(), IMAGE);
}

#[derive(Default)]
struct MemoryStorage {
    steps: Vec<&'static str>,
    fail: Option<&'static str>,
    staged: Vec<u8>,
    published: Option<Vec<u8>>,
}

impl SealStorage for MemoryStorage {
    fn destination(&mut self, expected: &[u8]) -> std::io::Result<Destination> {
        Ok(match self.published.as_deref() {
            None => Destination::Missing,
            Some(bytes) if bytes == expected => Destination::Identical,
            Some(_) => Destination::Different,
        })
    }

    fn temporary(&mut self) -> std::io::Result<&mut dyn std::io::Write> {
        self.steps.push("write");
        self.staged.clear();
        Ok(self)
    }

    fn sync_file(&mut self) -> std::io::Result<()> {
        self.step("file sync")
    }

    fn rename(&mut self) -> std::io::Result<()> {
        self.step("rename")?;
        self.published = Some(std::mem::take(&mut self.staged));
        Ok(())
    }

    fn sync_directory(&mut self) -> std::io::Result<()> {
        self.step("directory sync")
    }
}

impl std::io::Write for MemoryStorage {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let count = if self.fail == Some("write") {
            bytes.len().min(5usize.saturating_sub(self.staged.len()))
        } else {
            bytes.len()
        };
        self.staged.extend_from_slice(&bytes[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl MemoryStorage {
    fn step(&mut self, name: &'static str) -> std::io::Result<()> {
        self.steps.push(name);
        if self.fail == Some(name) {
            return Err(std::io::Error::other(name));
        }
        Ok(())
    }
}

const BARRIERS: [&str; 4] = ["write", "file sync", "rename", "directory sync"];

#[test]
fn publishes_in_order_before_retiring_the_source() {
    let mut storage = MemoryStorage::default();
    let mut retired = false;

    seal(&mut storage, IMAGE, || retired = true).unwrap();

    assert_eq!(storage.steps, BARRIERS);
    assert_eq!(storage.published.as_deref(), Some(IMAGE));
    assert!(retired);
}

#[test]
fn preserves_the_source_at_every_failed_barrier() {
    for (index, barrier) in BARRIERS.into_iter().enumerate() {
        let mut storage = MemoryStorage {
            fail: Some(barrier),
            ..MemoryStorage::default()
        };
        let mut wal = vec![29];
        let mut head = vec![1.25];

        let result = seal(&mut storage, IMAGE, || {
            wal.clear();
            head.clear();
        });

        assert!(matches!(
            (barrier, result),
            ("write", Err(SealError::Write(_)))
                | ("file sync", Err(SealError::FileSync(_)))
                | ("rename", Err(SealError::Rename(_)))
                | ("directory sync", Err(SealError::DirectorySync(_)))
        ));
        assert_eq!(storage.steps, BARRIERS[..=index]);
        assert_eq!(storage.published.as_deref(), (index == 3).then_some(IMAGE));
        if barrier == "write" {
            assert_eq!(storage.staged, IMAGE[..5]);
        }
        assert_eq!(wal, [29]);
        assert_eq!(head, [1.25]);
    }
}

#[test]
fn restart_confirms_the_existing_image_without_renaming_again() {
    let mut storage = MemoryStorage {
        fail: Some("directory sync"),
        ..MemoryStorage::default()
    };
    assert!(matches!(
        seal(&mut storage, IMAGE, || panic!(
            "retired before confirmation"
        )),
        Err(SealError::DirectorySync(_))
    ));

    let mut restarted = MemoryStorage {
        published: storage.published,
        ..MemoryStorage::default()
    };
    assert_eq!(seal(&mut restarted, IMAGE, || 7).unwrap(), 7);
    assert_eq!(restarted.steps, ["directory sync"]);
    assert_eq!(restarted.published.as_deref(), Some(IMAGE));
}

#[test]
fn invalid_images_do_not_begin_publication() {
    let mut storage = MemoryStorage::default();
    assert!(matches!(
        seal(&mut storage, &IMAGE[..5], || panic!(
            "retired invalid image"
        )),
        Err(SealError::InvalidImage(_))
    ));
    assert!(storage.steps.is_empty());
}

#[test]
fn destination_collision_preserves_existing_bytes() {
    let fixture = Fixture::new();
    let destination = fixture.0.join("7.seg");
    fs::write(&destination, b"existing").unwrap();

    assert!(matches!(
        seal(&mut FileSeal::new(destination.clone()), IMAGE, || {
            panic!("retired on collision")
        }),
        Err(SealError::Collision)
    ));
    assert_eq!(fs::read(&destination).unwrap(), b"existing");
    assert!(!destination.with_extension("seg.tmp").exists());
}

#[cfg(unix)]
#[test]
fn dangling_destination_symlink_is_a_collision() {
    let fixture = Fixture::new();
    let destination = fixture.0.join("7.seg");
    let target = fixture.0.join("absent");
    std::os::unix::fs::symlink(&target, &destination).unwrap();

    assert!(matches!(
        seal(&mut FileSeal::new(destination.clone()), IMAGE, || {
            panic!("retired on collision")
        }),
        Err(SealError::Collision)
    ));
    assert_eq!(fs::read_link(destination).unwrap(), target);
}
