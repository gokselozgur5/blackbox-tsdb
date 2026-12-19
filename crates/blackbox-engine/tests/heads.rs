use blackbox_engine::{
    engine::Engine,
    head::Head,
    seal::{Destination, SealStorage},
};
use blackbox_wal::{AppendIo, RepairIo, Sample, SeriesId, WalAppender, WalHeader};
use std::io;

const SERIES: SeriesId = SeriesId(3);
const BOUNDARY: Sample = Sample {
    t_ns: 29,
    value: 1.25,
};

struct MemoryWal(Vec<u8>);

impl MemoryWal {
    fn new() -> Self {
        Self(
            WalHeader {
                flags: 0,
                created_ns: 0,
            }
            .encode()
            .to_vec(),
        )
    }
}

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

const IMAGE: &[u8] = b"\
    \x42\x53\x45\x47\x01\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\
    \x1d\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x1d\x57\xda\xe6\
    \xa1\x12\x5b\xea\x03\x00\x00\x00\x01\x00\x00\x00\xa0\x00\x00\x00\
    \x40\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x1d\x3f\xf4\x00\x00\
    \x00\x00\x00\x00\x03\x00\x00\x00\x01\x00\x00\x00\x1d\x00\x00\x00\
    \x00\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\x20\x00\x00\x00\
    \x24\x00\x00\x00\x44\x00\x00\x00\x00\x00\x00\x00\xc5\xb2\x83\x79\
    \x47\x45\x53\x42";

struct Storage<F> {
    staged: Vec<u8>,
    published: Option<Vec<u8>>,
    sync_directory: F,
}

impl<F: FnMut() -> io::Result<()>> SealStorage for Storage<F> {
    fn destination(&mut self, expected: &[u8]) -> io::Result<Destination> {
        Ok(match self.published.as_deref() {
            None => Destination::Missing,
            Some(bytes) if bytes == expected => Destination::Identical,
            Some(_) => Destination::Different,
        })
    }

    fn temporary(&mut self) -> io::Result<&mut dyn io::Write> {
        self.staged.clear();
        Ok(&mut self.staged)
    }

    fn sync_file(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn rename(&mut self) -> io::Result<()> {
        self.published = Some(std::mem::take(&mut self.staged));
        Ok(())
    }

    fn sync_directory(&mut self) -> io::Result<()> {
        (self.sync_directory)()
    }
}
