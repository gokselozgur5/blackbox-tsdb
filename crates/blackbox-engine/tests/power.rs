//! Power-loss schedules checked against the appends the engine acknowledged.

use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{
    decode_sample, plan_repair, AppendIo, CallSequence, InjectedFault, RecordingIo, RepairIo,
    Sample, SeriesId, WalAppender, WalHeader, WAL_HEADER_LEN,
};
use std::io;

// Series, timestamp and value bits.
type Entry = (u32, i64, u64);

// Where the last append is interrupted, always before its sync completes.
#[derive(Clone, Copy, Debug)]
enum Cut {
    Write,
    Torn(usize),
    Sync,
}

// Appends that must be acknowledged, then one that is interrupted.
#[derive(Debug)]
struct Plan {
    acked: Vec<Entry>,
    interrupted: Entry,
    cut: Cut,
    // Unsynced bytes that reach the medium before power is lost.
    keep: usize,
}

// An append-only file that separates written bytes from synced bytes.
#[derive(Debug, PartialEq)]
struct Disk {
    bytes: Vec<u8>,
    synced: usize,
}

impl Disk {
    fn new() -> Self {
        let header = WalHeader {
            flags: 0,
            created_ns: 0,
        };
        let bytes = header.encode().to_vec();
        let synced = bytes.len();
        Self { bytes, synced }
    }

    // Synced bytes survive, plus at most `keep` bytes of the unsynced tail.
    fn power_loss(&mut self, keep: usize) {
        self.synced += keep.min(self.bytes.len() - self.synced);
        self.bytes.truncate(self.synced);
    }
}

impl RepairIo for Disk {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.bytes.truncate(len as usize);
        self.synced = self.synced.min(self.bytes.len());
        Ok(())
    }
    fn sync(&mut self) -> io::Result<()> {
        self.synced = self.bytes.len();
        Ok(())
    }
}

impl AppendIo for Disk {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

fn inject(io: &mut RecordingIo<Disk>, plan: &Plan) {
    // Call 0 reads the header and each acknowledged append writes and syncs.
    let write = 1 + 2 * plan.acked.len();
    let fail = InjectedFault::Fail {
        kind: io::ErrorKind::Other,
    };
    match plan.cut {
        Cut::Write => io.inject(write, fail),
        Cut::Torn(written) => {
            io.inject(write, InjectedFault::ShortWrite { written });
            io.inject(write + 1, fail);
        }
        Cut::Sync => io.inject(write + 1, fail),
    }
}

fn append<B: AppendIo>(engine: &Engine, wal: &mut WalAppender<'_, B>, entry: Entry) -> bool {
    let (series, t_ns, bits) = entry;
    let value = f64::from_bits(bits);
    let sample = Sample { t_ns, value };
    engine.append(wal, SeriesId(series), sample).is_ok()
}

// Returns the oracle, built only from what `append` acknowledged.
fn drive(plan: &Plan, io: &mut impl AppendIo) -> (Vec<Entry>, Engine) {
    let engine = Engine::new(Head::default());
    let mut wal = WalAppender::open(io).expect("open a clean WAL");
    let mut oracle = Vec::new();
    for &entry in plan.acked.iter().chain([&plan.interrupted]) {
        if append(&engine, &mut wal, entry) {
            oracle.push(entry);
        }
    }
    (oracle, engine)
}

// Repairs the WAL and decodes every record left in it.
fn recover(disk: &mut Disk) -> Option<Vec<Entry>> {
    let bytes = plan_repair(disk).ok()?.apply().ok()?;
    let mut entries = Vec::new();
    let mut offset = WAL_HEADER_LEN;
    while offset < bytes.len() {
        let (series, sample, consumed) = decode_sample(&bytes[offset..], offset as u64).ok()?;
        entries.push((series.0, sample.t_ns, sample.value.to_bits()));
        offset += consumed;
    }
    Some(entries)
}

// A live snapshot must show exactly the acknowledged samples.
fn visible(engine: &Engine, oracle: &[Entry]) -> bool {
    let snapshot = engine.snapshot().expect("engine lock");
    (1..=3).all(|series| {
        let scanned = snapshot.scan(SeriesId(series), i64::MIN, i64::MAX);
        let scanned = scanned.expect("scan the head").into_iter();
        let expected = oracle.iter().filter(|entry| entry.0 == series);
        scanned
            .map(|sample| (series, sample.t_ns, sample.value.to_bits()))
            .eq(expected.copied())
    })
}

// Crashes and restarts once. Returns whether the interrupted sample survived.
fn check(seed: u64, plan: &Plan) -> bool {
    let mut io = RecordingIo::new(Disk::new());
    inject(&mut io, plan);
    let (oracle, engine) = drive(plan, &mut io);
    let calls: CallSequence = io.sequence().clone();
    let mut disk = std::mem::replace(io.inner_mut(), Disk::new());
    let live = oracle == plan.acked && visible(&engine, &oracle);
    disk.power_loss(plan.keep);
    let recovered = recover(&mut disk);
    let mut with_interrupted = oracle.clone();
    with_interrupted.push(plan.interrupted);
    let present = recovered.as_ref() == Some(&with_interrupted);
    assert!(
        live && (present || recovered.as_ref() == Some(&oracle)),
        "seed {seed:#x}\n{plan:?}\nacknowledged {oracle:?}\nrecovered {recovered:?}\n{calls:#?}"
    );
    present
}

#[test]
fn an_interrupted_b_is_not_acknowledged() {
    let a = (1, 10, 1.0f64.to_bits());
    let b = (1, 11, 2.0f64.to_bits());
    for cut in [Cut::Write, Cut::Torn(5), Cut::Sync] {
        let plan = Plan {
            acked: vec![a],
            interrupted: b,
            cut,
            keep: 0,
        };
        let mut io = RecordingIo::new(Disk::new());
        inject(&mut io, &plan);
        let (oracle, engine) = drive(&plan, &mut io);
        assert!(oracle == [a] && visible(&engine, &oracle), "{plan:?}");
        io.inner_mut().power_loss(plan.keep);
        assert_eq!(recover(io.inner_mut()), Some(oracle), "{plan:?}");
    }
}

#[test]
fn acknowledged_a_survives_an_interrupted_b() {
    let a = (1, 10, 1.0f64.to_bits());
    let b = (1, 11, 2.0f64.to_bits());
    for (keep, survives) in [(0, false), (usize::MAX, true)] {
        let plan = Plan {
            acked: vec![a],
            interrupted: b,
            cut: Cut::Sync,
            keep,
        };
        assert_eq!(check(0, &plan), survives, "{plan:?}");
    }
}

#[test]
fn power_loss_keeps_synced_bytes_and_a_bounded_tail() {
    let mut disk = Disk::new();
    let synced = disk.bytes.clone();
    disk.write_at_end(b"tail").unwrap();
    disk.power_loss(2);
    assert_eq!(disk.bytes, [synced.as_slice(), b"ta"].concat());
}
