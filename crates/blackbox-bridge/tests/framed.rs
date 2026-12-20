use blackbox_bridge::framed::{ingest_framed, FrameDecoder, FrameError, MAX_FRAME_LEN};
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{AppendIo, RepairIo, Sample, SeriesId, WalAppender, WalHeader};
use std::io;

struct MemoryWal(Vec<u8>);

impl RepairIo for MemoryWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.0.clone())
    }
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.0.truncate(len as usize);
        Ok(())
    }
    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

fn open() -> (MemoryWal, Engine) {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    (
        MemoryWal(header.encode().to_vec()),
        Engine::new(Head::new(4, 8)),
    )
}

fn sample_bytes(series: u32, t_ns: i64, value: f64) -> [u8; 20] {
    let mut out = [0; 20];
    out[..4].copy_from_slice(&series.to_le_bytes());
    out[4..12].copy_from_slice(&t_ns.to_le_bytes());
    out[12..].copy_from_slice(&value.to_bits().to_le_bytes());
    out
}

fn frame(payload: &[u8]) -> Vec<u8> {
    let mut out = (payload.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(payload);
    out
}

fn two_batches() -> Vec<u8> {
    let mut first = sample_bytes(1, 100, 1.25).to_vec();
    first.extend_from_slice(&sample_bytes(2, 101, -0.0));
    let mut bytes = frame(&first);
    bytes.extend(frame(&sample_bytes(1, 102, 2.5)));
    bytes
}

#[test]
fn recovers_framed_batches_across_stream_splits() {
    let bytes = two_batches();
    let mut decoder = FrameDecoder::new();
    let mut decoded = Vec::new();
    for chunk in bytes.chunks(1) {
        decoded.extend(decoder.push(chunk).unwrap());
    }
    decoder.finish().unwrap();
    assert_eq!(decoded.len(), 3);
    assert_eq!(decoded[0].series, SeriesId(1));
    assert_eq!(decoded[0].sample.t_ns, 100);
    assert_eq!(decoded[0].sample.value.to_bits(), 1.25f64.to_bits());
    assert_eq!(decoded[1].series, SeriesId(2));
    assert_eq!(decoded[1].sample.value.to_bits(), (-0.0f64).to_bits());
    assert_eq!(
        decoded[2].sample,
        Sample {
            t_ns: 102,
            value: 2.5
        }
    );

    let (mut backend, engine) = open();
    let n = {
        let mut wal = WalAppender::open(&mut backend).unwrap();
        ingest_framed(bytes.as_slice(), &engine, &mut wal).unwrap()
    };
    assert_eq!(n, 3);
    let snap = engine.snapshot().unwrap();
    let ax = snap.scan(SeriesId(1), i64::MIN, i64::MAX).unwrap();
    assert_eq!(ax[0].value.to_bits(), 1.25f64.to_bits());
    assert_eq!(ax[1].t_ns, 102);
}

#[test]
fn rejects_oversized_lengths_and_truncated_final_messages() {
    let oversized = (MAX_FRAME_LEN + 1).to_le_bytes();
    let mut decoder = FrameDecoder::new();
    assert_eq!(
        decoder.push(&oversized).unwrap_err(),
        FrameError::Oversized {
            len: MAX_FRAME_LEN + 1
        }
    );

    let (mut backend, engine) = open();
    let mut bytes = frame(&sample_bytes(1, 100, 1.25));
    bytes.extend_from_slice(&(MAX_FRAME_LEN + 20).to_le_bytes());
    let err = {
        let mut wal = WalAppender::open(&mut backend).unwrap();
        ingest_framed(bytes.as_slice(), &engine, &mut wal).unwrap_err()
    };
    assert_eq!(
        err,
        FrameError::Oversized {
            len: MAX_FRAME_LEN + 20
        }
    );
    let snap = engine.snapshot().unwrap();
    let kept = snap.scan(SeriesId(1), i64::MIN, i64::MAX).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].t_ns, 100);

    let (mut backend, engine) = open();
    let mut truncated = frame(&sample_bytes(1, 100, 1.25));
    truncated.extend_from_slice(&frame(&sample_bytes(1, 101, 2.5))[..7]);
    let err = {
        let mut wal = WalAppender::open(&mut backend).unwrap();
        ingest_framed(truncated.as_slice(), &engine, &mut wal).unwrap_err()
    };
    assert_eq!(err, FrameError::Truncated);
    let snap = engine.snapshot().unwrap();
    let kept = snap.scan(SeriesId(1), i64::MIN, i64::MAX).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].value.to_bits(), 1.25f64.to_bits());
}
