use blackbox_engine::seal::{seal, Destination, FileSeal, SealStorage};
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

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
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let path = std::env::temp_dir().join(format!(
            "blackbox-seal-{}-{}",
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
        self.step("write")?;
        self.staged.clear();
        Ok(&mut self.staged)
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

impl MemoryStorage {
    fn step(&mut self, name: &'static str) -> std::io::Result<()> {
        self.steps.push(name);
        if self.fail == Some(name) {
            return Err(std::io::Error::other(name));
        }
        Ok(())
    }
}
