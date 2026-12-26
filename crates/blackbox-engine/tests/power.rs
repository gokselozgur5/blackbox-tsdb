//! Power-loss schedules checked against the appends the engine acknowledged.

use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{
    decode_sample, plan_repair, AppendIo, CallSequence, InjectedFault, RecordingIo, RepairIo,
    ReplayIo, Sample, SeriesId, WalAppender, WalHeader, WAL_HEADER_LEN,
};
use std::io;

const SEEDS: [u64; 10] = [1, 2, 3, 5, 8, 13, 21, 34, 55, 89];
const SCHEDULES_PER_SEED: u64 = 1000;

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

// SplitMix64, so a printed seed rebuilds the same plan on every host.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut mixed = *state;
    mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    mixed ^ (mixed >> 31)
}

fn plan(seed: u64) -> Plan {
    let mut state = seed;
    let mut t_ns = 0;
    let count = next(&mut state) % 8;
    // Timestamps never decrease, within a series or across series.
    let mut entries: Vec<Entry> = (0..=count)
        .map(|_| {
            t_ns += (next(&mut state) % 3) as i64;
            let series = 1 + (next(&mut state) % 3) as u32;
            (series, t_ns, next(&mut state))
        })
        .collect();
    let interrupted = entries.pop().expect("at least one entry");
    // A sample frame is 26 bytes long.
    let cut = match next(&mut state) % 3 {
        0 => Cut::Write,
        1 => Cut::Torn(1 + (next(&mut state) % 25) as usize),
        _ => Cut::Sync,
    };
    // Half of the losses keep the whole frame, the rest cut inside it.
    let keep = match next(&mut state) % 2 {
        0 => 26,
        _ => (next(&mut state) % 26) as usize,
    };
    Plan {
        acked: entries,
        interrupted,
        cut,
        keep,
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

// Rebuilds an engine the way a restart does, from the repaired WAL alone.
fn reopen(disk: &Disk) -> Option<Engine> {
    Engine::reopen(Head::default(), Vec::new(), &disk.bytes).ok()
}

// A snapshot must show exactly the expected samples.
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

// The printed calls must replay in order to the same acknowledgments.
fn replays(plan: &Plan, calls: &CallSequence, oracle: &[Entry]) -> bool {
    let mut io = ReplayIo::new(Disk::new(), calls.clone());
    let (acknowledged, _) = drive(plan, &mut io);
    io.index() == calls.len() && acknowledged == oracle
}

// Each recovered series must accept an append at its last timestamp.
fn resumes(engine: &Engine, disk: &mut Disk, kept: &[Entry]) -> bool {
    let Ok(mut wal) = WalAppender::open(disk) else {
        return false;
    };
    (1..=3).all(|series| {
        let last = kept.iter().rev().find(|entry| entry.0 == series);
        last.is_none_or(|&entry| append(engine, &mut wal, entry))
    })
}

// Each recovered series must refuse a timestamp older than its last one.
fn refuses_older(engine: &Engine, kept: &[Entry]) -> bool {
    // An empty WAL leaves only the engine's own frontier to refuse.
    let mut empty = Disk::new();
    let Ok(mut wal) = WalAppender::open(&mut empty) else {
        return false;
    };
    (1..=3).all(|series| {
        let last = kept.iter().rev().find(|entry| entry.0 == series);
        last.is_none_or(|&(_, prev_ns, bits)| {
            let value = f64::from_bits(bits);
            let t_ns = prev_ns - 1;
            let sample = Sample { t_ns, value };
            let result = engine.append(&mut wal, SeriesId(series), sample);
            let error = format!("{result:?}");
            error.contains("OutOfOrderTimestamp") && error.contains(&format!("prev_ns: {prev_ns},"))
        })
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
    let replayed = replays(plan, &calls, &oracle);
    disk.power_loss(plan.keep);
    let recovered = recover(&mut disk);
    let mut with_interrupted = oracle.clone();
    with_interrupted.push(plan.interrupted);
    let present = recovered.as_ref() == Some(&with_interrupted);
    let kept = if present { &with_interrupted } else { &oracle };
    let restarted = reopen(&disk);
    let rebuilt = restarted.as_ref().is_some_and(|e| visible(e, kept));
    let refused = restarted.as_ref().is_some_and(|e| refuses_older(e, kept));
    let resumed = restarted.is_some_and(|e| resumes(&e, &mut disk, kept));
    assert!(
        live && replayed && rebuilt && refused && resumed && recovered.as_ref() == Some(kept),
        "seed {seed:#x}\n{plan:?}\nacknowledged {oracle:?}\nrecovered {recovered:?}\nrebuilt {rebuilt}\nrefused {refused}\nresumed {resumed}\n{calls:#?}"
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
        assert_eq!(recover(io.inner_mut()), Some(oracle.clone()), "{plan:?}");
        let restarted = reopen(io.inner_mut()).expect("reopen the repaired WAL");
        assert!(visible(&restarted, &oracle), "{plan:?}");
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
fn a_restarted_engine_continues_from_the_recovered_frontier() {
    let a = (1, 10, 1.0f64.to_bits());
    let b = (1, 11, 2.0f64.to_bits());
    for (keep, kept, prev_ns) in [(0, vec![a], 10), (usize::MAX, vec![a, b], 11)] {
        let plan = Plan {
            acked: vec![a],
            interrupted: b,
            cut: Cut::Sync,
            keep,
        };
        let mut io = RecordingIo::new(Disk::new());
        inject(&mut io, &plan);
        drive(&plan, &mut io);
        let disk = io.inner_mut();
        disk.power_loss(plan.keep);
        recover(disk).expect("repair the WAL");
        let engine = reopen(disk).expect("reopen the repaired WAL");
        assert!(visible(&engine, &kept), "{plan:?}");
        // An empty WAL leaves only the engine's own frontier to refuse.
        let mut empty = Disk::new();
        let mut wal = WalAppender::open(&mut empty).expect("open an empty WAL");
        let refused = format!("prev_ns: {prev_ns},");
        let sample = Sample {
            t_ns: prev_ns - 1,
            value: 3.0,
        };
        let error = engine.append(&mut wal, SeriesId(1), sample).unwrap_err();
        assert!(format!("{error:?}").contains(&refused), "{error:?}");
        let mut wal = WalAppender::open(disk).expect("open the repaired WAL");
        assert!(
            append(&engine, &mut wal, (1, prev_ns, 3.0f64.to_bits())),
            "{plan:?}"
        );
    }
}

#[test]
fn ten_thousand_seeded_interruptions_lose_and_invent_nothing() {
    let started = std::time::Instant::now();
    let (mut present, mut absent) = (0, 0);
    for base in SEEDS {
        for index in 0..SCHEDULES_PER_SEED {
            let seed = base << 32 | index;
            if check(seed, &plan(seed)) {
                present += 1;
            } else {
                absent += 1;
            }
        }
    }
    assert!(present + absent >= 10_000);
    // Both allowed outcomes must occur, or the schedules test too little.
    assert!(present > 0 && absent > 0);
    let elapsed = started.elapsed();
    eprintln!("present {present}, absent {absent}, {elapsed:?}");
}

#[test]
fn power_loss_keeps_synced_bytes_and_a_bounded_tail() {
    let mut disk = Disk::new();
    let synced = disk.bytes.clone();
    disk.write_at_end(b"tail").unwrap();
    disk.power_loss(2);
    assert_eq!(disk.bytes, [synced.as_slice(), b"ta"].concat());
}
