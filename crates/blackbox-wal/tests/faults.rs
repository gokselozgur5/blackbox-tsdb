use blackbox_wal::{
    plan_repair, CallResult, InjectedFault, RecordingIo, Sample, SeriesId, StorageCall, WalAppender,
};
use std::io::ErrorKind;

// Independently archived WAL v1 bytes. Little-endian, not produced by the crate.
const HEADER: [u8; 16] = *b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0";
const FRAME_A: [u8; 26] = [
    0x78, 0x00, 0x67, 0x9b, 8, 0, 7, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80,
];
const FRAME_B: [u8; 26] = [
    0xad, 0xae, 0xe3, 0x5c, 8, 0, 7, 0, 0, 0, 43, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xf8, 0x3f,
];
const SERIES: SeriesId = SeriesId(7);
const SAMPLES: [Sample; 2] = [
    Sample {
        t_ns: 42,
        value: f64::from_bits(0x8000_0000_0000_0000),
    },
    Sample {
        t_ns: 43,
        value: f64::from_bits(0x3ff8_0000_0000_0000),
    },
];

struct MemoryWal {
    bytes: Vec<u8>,
    durable: Vec<u8>,
}

impl MemoryWal {
    fn new() -> Self {
        Self {
            bytes: HEADER.to_vec(),
            durable: HEADER.to_vec(),
        }
    }

    fn power_loss(&mut self) {
        self.bytes.clone_from(&self.durable);
    }
}

impl blackbox_wal::RepairIo for MemoryWal {
    fn read_snapshot(&mut self) -> std::io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }

    fn truncate(&mut self, len: u64) -> std::io::Result<()> {
        self.bytes.truncate(len as usize);
        Ok(())
    }

    fn sync(&mut self) -> std::io::Result<()> {
        self.durable.clone_from(&self.bytes);
        Ok(())
    }
}

impl blackbox_wal::AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

fn records(bytes: &[u8]) -> Vec<(u32, i64, u64)> {
    let mut out = Vec::new();
    let mut offset = HEADER.len();
    while offset + 26 <= bytes.len() {
        let series = u32::from_le_bytes(bytes[offset + 6..offset + 10].try_into().unwrap());
        let t_ns = i64::from_le_bytes(bytes[offset + 10..offset + 18].try_into().unwrap());
        let bits = u64::from_le_bytes(bytes[offset + 18..offset + 26].try_into().unwrap());
        out.push((series, t_ns, bits));
        offset += 26;
    }
    out
}

fn acknowledged_prefix(count: usize) -> Vec<u8> {
    let mut bytes = HEADER.to_vec();
    if count > 0 {
        bytes.extend_from_slice(&FRAME_A);
    }
    if count > 1 {
        bytes.extend_from_slice(&FRAME_B);
    }
    bytes
}

struct Outcome {
    wal: RecordingIo<MemoryWal>,
    acknowledged: usize,
}

fn run(inject: Option<(usize, InjectedFault)>) -> Outcome {
    let mut wal = RecordingIo::new(MemoryWal::new());
    if let Some((index, fault)) = inject {
        wal.inject(index, fault);
    }
    let mut acknowledged = 0;
    if let Ok(mut appender) = WalAppender::open(&mut wal) {
        for sample in SAMPLES {
            if appender.append(SERIES, sample).is_err() {
                break;
            }
            acknowledged += 1;
        }
    }
    Outcome { wal, acknowledged }
}

fn faults_for(call: &StorageCall) -> Vec<InjectedFault> {
    match call {
        StorageCall::WriteAtEnd { .. } => vec![
            InjectedFault::ShortWrite { written: 1 },
            InjectedFault::Fail {
                kind: ErrorKind::Interrupted,
            },
        ],
        StorageCall::Sync => vec![
            InjectedFault::Fail {
                kind: ErrorKind::Interrupted,
            },
            InjectedFault::Fail {
                kind: ErrorKind::Other,
            },
        ],
        StorageCall::ReadSnapshot | StorageCall::Truncate { .. } => vec![InjectedFault::Fail {
            kind: ErrorKind::Interrupted,
        }],
    }
}

#[test]
fn injects_short_writes_interrupts_and_failed_syncs_at_operation_indices() {
    let clean = run(None);
    assert_eq!(clean.acknowledged, 2, "first failing input: clean session");
    for recorded in clean.wal.sequence().calls() {
        for fault in faults_for(&recorded.call) {
            let outcome = run(Some((recorded.index, fault)));
            let got = &outcome.wal.sequence().calls()[recorded.index];
            match fault {
                InjectedFault::ShortWrite { written } => assert_eq!(
                    got.result,
                    CallResult::Wrote(written),
                    "first failing input: index {} {fault:?}",
                    recorded.index
                ),
                InjectedFault::Fail { kind } => assert_eq!(
                    got.result,
                    CallResult::Failed(kind),
                    "first failing input: index {} {fault:?}",
                    recorded.index
                ),
            }
        }
    }
}

#[test]
fn recovers_acknowledged_records_without_advancing_the_durable_boundary() {
    let clean = run(None);
    let mut cases = vec![None];
    for recorded in clean.wal.sequence().calls() {
        for fault in faults_for(&recorded.call) {
            cases.push(Some((recorded.index, fault)));
        }
    }
    for case in cases {
        let mut outcome = run(case);
        let expected = acknowledged_prefix(outcome.acknowledged);
        assert_eq!(
            outcome.wal.inner_mut().durable,
            expected,
            "first failing input: {case:?} durable boundary"
        );
        outcome.wal.inner_mut().power_loss();
        let recovered = plan_repair(outcome.wal.inner_mut())
            .and_then(|plan| plan.apply())
            .unwrap_or_else(|err| panic!("first failing input: {case:?} {err:?}"));
        assert_eq!(
            recovered, expected,
            "first failing input: {case:?} recovered bytes"
        );
        assert_eq!(
            records(&recovered),
            records(&expected),
            "first failing input: {case:?} recovered records"
        );
    }
}
