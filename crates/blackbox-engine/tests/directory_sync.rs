#![cfg(unix)]
use blackbox_segment::{blocks::decode_block, footer::SegmentView};
use blackbox_wal::{decode_sample, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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

const ACKED: (u32, i64, u64) = (3, 29, 1.25f64.to_bits());

fn acknowledge(path: &Path) -> Vec<u8> {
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
            SeriesId(ACKED.0),
            Sample {
                t_ns: ACKED.1,
                value: f64::from_bits(ACKED.2),
            },
        )
        .unwrap();
    fs::read(path).unwrap()
}

fn read_wal(bytes: &[u8]) -> Vec<(u32, i64, u64)> {
    WalHeader::decode(bytes).unwrap();
    let mut offset = blackbox_wal::WAL_HEADER_LEN;
    let mut history = Vec::new();
    while offset < bytes.len() {
        let (series, sample, size) = decode_sample(&bytes[offset..], offset as u64).unwrap();
        history.push((series.0, sample.t_ns, sample.value.to_bits()));
        offset += size;
    }
    history
}

fn read_segment(bytes: &[u8]) -> Vec<(u32, i64, u64)> {
    let view = SegmentView::open(bytes).unwrap();
    let mut history = Vec::new();
    for (entry, block) in view.blocks() {
        let decoded = decode_block(block).unwrap();
        history.extend(
            decoded
                .samples
                .into_iter()
                .map(|sample| (entry.series_id.0, sample.t_ns, sample.value.to_bits())),
        );
    }
    history
}

fn recover(root: &Path) -> Vec<(u32, i64, u64)> {
    let wal = root.join("head.wal");
    let segment = root.join("7.seg");
    let from_wal = wal.exists().then(|| read_wal(&fs::read(&wal).unwrap()));
    let from_seg = segment
        .exists()
        .then(|| read_segment(&fs::read(&segment).unwrap()));
    match (from_wal, from_seg) {
        (Some(wal), Some(seg)) => {
            assert_eq!(wal, seg);
            wal
        }
        (Some(wal), None) => wal,
        (None, Some(seg)) => seg,
        (None, None) => Vec::new(),
    }
}

#[derive(Clone)]
struct Inode {
    live: Vec<u8>,
    durable: Option<Vec<u8>>,
}

#[derive(Clone, Default)]
struct DirectoryModel {
    next_inode: u32,
    inodes: BTreeMap<u32, Inode>,
    live: BTreeMap<String, u32>,
    durable_names: BTreeMap<String, u32>,
}

impl DirectoryModel {
    fn write(&mut self, name: &str, bytes: &[u8]) {
        if let Some(&id) = self.live.get(name) {
            self.inodes.get_mut(&id).unwrap().live = bytes.to_vec();
            return;
        }
        let id = self.next_inode;
        self.next_inode += 1;
        self.inodes.insert(
            id,
            Inode {
                live: bytes.to_vec(),
                durable: None,
            },
        );
        self.live.insert(name.to_string(), id);
    }

    fn sync_file(&mut self, name: &str) {
        let id = self.live[name];
        let inode = self.inodes.get_mut(&id).unwrap();
        inode.durable = Some(inode.live.clone());
    }

    fn rename(&mut self, from: &str, to: &str) {
        let id = self.live.remove(from).expect("rename source");
        self.live.insert(to.to_string(), id);
    }

    fn sync_directory(&mut self) {
        self.durable_names = self.live.clone();
    }

    fn crash(&mut self, persist_rename: bool) {
        self.inodes.retain(|_, inode| inode.durable.is_some());
        for inode in self.inodes.values_mut() {
            inode.live = inode.durable.clone().unwrap();
        }
        if persist_rename {
            self.durable_names = self.live.clone();
        } else {
            self.live = self.durable_names.clone();
        }
        self.live.retain(|_, id| self.inodes.contains_key(id));
        self.durable_names
            .retain(|_, id| self.inodes.contains_key(id));
    }

    fn bytes(&self, name: &str) -> Option<&[u8]> {
        self.live
            .get(name)
            .and_then(|id| self.inodes.get(id))
            .map(|inode| inode.live.as_slice())
    }

    fn materialize(&self, root: &Path) {
        for entry in fs::read_dir(root).unwrap() {
            fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for (name, id) in &self.live {
            fs::write(root.join(name), &self.inodes[id].live).unwrap();
        }
    }
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let path = std::env::temp_dir().join(format!(
            "blackbox-directory-{}-{}-{sequence}",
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
fn disposable_fixture_starts_empty_and_is_removed() {
    let path = {
        let fixture = Fixture::new();
        assert!(fixture.0.is_dir());
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 0);
        fixture.0.clone()
    };
    assert!(!path.exists());
}

#[test]
fn synced_file_survives_when_a_volatile_rename_is_discarded() {
    let fixture = Fixture::new();
    let original = IMAGE.to_vec();
    let mut model = DirectoryModel::default();
    model.write("7.seg.tmp", IMAGE);
    model.sync_file("7.seg.tmp");
    model.sync_directory();
    model.rename("7.seg.tmp", "7.seg");
    model.materialize(&fixture.0);
    assert_eq!(fs::read(fixture.0.join("7.seg")).unwrap(), original);
    assert!(!fixture.0.join("7.seg.tmp").exists());

    model.crash(false);
    model.materialize(&fixture.0);
    assert!(!fixture.0.join("7.seg").exists());
    let recovered = fs::read(fixture.0.join("7.seg.tmp")).unwrap();
    assert_eq!(
        recovered, original,
        "original={original:?} recovered={recovered:?}"
    );
    assert_eq!(model.bytes("7.seg.tmp"), Some(original.as_slice()));
}

fn publish_until_rename(root: &Path) -> (DirectoryModel, Vec<u8>, Vec<u8>) {
    let wal_bytes = acknowledge(&root.join("head.wal"));
    let mut model = DirectoryModel::default();
    model.write("head.wal", &wal_bytes);
    model.sync_file("head.wal");
    model.write("7.seg.tmp", IMAGE);
    model.sync_file("7.seg.tmp");
    model.sync_directory();
    model.rename("7.seg.tmp", "7.seg");
    (model, wal_bytes, IMAGE.to_vec())
}

#[test]
fn recovered_acknowledgements_match_before_and_after_the_directory_barrier() {
    let expected = [ACKED];
    for persist in [true, false] {
        let fixture = Fixture::new();
        let (mut model, wal_bytes, image) = publish_until_rename(&fixture.0);
        model.crash(persist);
        model.materialize(&fixture.0);
        assert_eq!(fs::read(fixture.0.join("head.wal")).unwrap(), wal_bytes);
        if persist {
            assert_eq!(fs::read(fixture.0.join("7.seg")).unwrap(), image);
        } else {
            assert!(!fixture.0.join("7.seg").exists());
            assert_eq!(fs::read(fixture.0.join("7.seg.tmp")).unwrap(), image);
        }
        assert_eq!(recover(&fixture.0), expected);
    }

    let fixture = Fixture::new();
    let (mut model, wal_bytes, image) = publish_until_rename(&fixture.0);
    model.sync_directory();
    for persist in [true, false] {
        let mut crashed = model.clone();
        crashed.crash(persist);
        crashed.materialize(&fixture.0);
        assert_eq!(fs::read(fixture.0.join("head.wal")).unwrap(), wal_bytes);
        assert_eq!(fs::read(fixture.0.join("7.seg")).unwrap(), image);
        assert!(!fixture.0.join("7.seg.tmp").exists());
        assert_eq!(recover(&fixture.0), expected);
    }
}
