use blackbox_wal::{AppendError, AppendIo, RepairIo, Sample, SeriesId, WalAppender};
use std::io;

struct Backend(Vec<u8>);

impl RepairIo for Backend {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.0.clone())
    }

    fn truncate(&mut self, _: u64) -> io::Result<()> {
        unreachable!()
    }

    fn sync(&mut self) -> io::Result<()> {
        if self.0.len() == 68 {
            return Err(io::ErrorKind::Other.into());
        }
        Ok(())
    }
}

impl AppendIo for Backend {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

#[test]
fn failed_sync_leaves_a_complete_frame_written_but_not_durable() {
    let mut backend = Backend(b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0".to_vec());
    let mut wal = WalAppender::open(&mut backend).unwrap();
    assert_eq!((wal.written_end(), wal.confirmed_durable_end()), (16, None));
    let sample = Sample {
        t_ns: 1,
        value: 2.0,
    };
    let series = SeriesId(3);
    wal.append(series, sample).unwrap();
    assert_eq!(
        (wal.written_end(), wal.confirmed_durable_end()),
        (42, Some(42))
    );
    assert_eq!(
        wal.append(series, sample),
        Err(AppendError::Io(io::ErrorKind::Other))
    );
    assert_eq!(
        (wal.written_end(), wal.confirmed_durable_end()),
        (68, Some(42))
    );
    assert_eq!(wal.append(series, sample), Err(AppendError::Poisoned));

    let mut reopened = WalAppender::open(&mut backend).unwrap();
    assert_eq!(reopened.written_end(), 68);
    assert_eq!(reopened.confirmed_durable_end(), None);
    reopened.append(series, sample).unwrap();
    assert_eq!(reopened.confirmed_durable_end(), Some(94));
}
