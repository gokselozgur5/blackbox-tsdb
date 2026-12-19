use blackbox_wal::{
    decode_sample, AppendIo, RepairIo, Sample, SeriesId, WalGroup, WalHeader, WAL_HEADER_LEN,
};
use std::io;

struct MemoryWal {
    bytes: Vec<u8>,
    syncs: usize,
}

impl RepairIo for MemoryWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.bytes.truncate(len as usize);
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        self.syncs += 1;
        Ok(())
    }
}

impl AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

fn new_wal() -> MemoryWal {
    let bytes = WalHeader {
        flags: 0,
        created_ns: 0,
    }
    .encode()
    .to_vec();
    MemoryWal { bytes, syncs: 0 }
}

fn open(wal: &mut MemoryWal) -> WalGroup<'_, MemoryWal> {
    WalGroup::open(wal, 2_usize.try_into().unwrap(), 10_u64.try_into().unwrap()).unwrap()
}

#[test]
fn empty_close_is_idempotent_and_does_not_sync() {
    let mut wal = new_wal();
    let mut group = open(&mut wal);
    assert_eq!(group.close(), Ok(()));
    assert_eq!(group.close(), Ok(()));
    drop(group);
    assert_eq!(wal.syncs, 0);
}

#[test]
fn close_before_deadline_persists_every_acknowledged_sample() {
    let mut wal = new_wal();
    let mut group = open(&mut wal);
    let series = SeriesId(7);
    let samples = [
        Sample {
            t_ns: 1,
            value: -0.0,
        },
        Sample {
            t_ns: 2,
            value: 3.0,
        },
    ];
    let tickets = samples.map(|sample| group.enqueue(0, series, sample).unwrap());
    assert!(!group.poll(9).unwrap());
    group.close().unwrap();
    assert!(tickets
        .iter()
        .all(|ticket| ticket.outcome() == Some(&Ok(()))));
    let end = group.durable_end();
    drop(group);

    assert_eq!(wal.syncs, 1);
    assert_eq!(open(&mut wal).durable_end(), end);
    let mut offset = WAL_HEADER_LEN;
    for expected in samples {
        let (id, sample, size) = decode_sample(&wal.bytes[offset..], offset as u64).unwrap();
        assert_eq!((id, sample.t_ns), (series, expected.t_ns));
        assert_eq!(sample.value.to_bits(), expected.value.to_bits());
        offset += size;
    }
    assert_eq!(offset, end);
}
