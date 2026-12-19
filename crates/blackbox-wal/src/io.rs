use std::io;

/// Exclusive access to one WAL for the lifetime of a repair session.
///
/// Implementations must prevent concurrent modification, including through
/// other handles, and keep all operations bound to the same source.
pub trait RepairIo {
    /// Reads the entire WAL starting at offset zero.
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>>;

    /// Shortens the WAL to the specified byte length.
    fn truncate(&mut self, len: u64) -> io::Result<()>;

    /// Makes the truncation durable.
    fn sync(&mut self) -> io::Result<()>;
}

/// A file backend holding an exclusive advisory lock until dropped.
pub struct LockedWal {
    file: std::fs::File,
}

impl LockedWal {
    /// Locks an existing read-write WAL handle.
    ///
    /// Writers must honor the same file lock. The caller must relinquish any
    /// duplicated handles and prevent replacement of the WAL during recovery.
    pub fn lock(file: std::fs::File) -> io::Result<Self> {
        file.lock()?;
        Ok(Self { file })
    }
}

impl RepairIo for LockedWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};

        self.file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::new();
        self.file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.file.set_len(len)
    }

    fn sync(&mut self) -> io::Result<()> {
        self.file.sync_all()
    }
}

/// Exclusive access to a WAL that supports appending and syncing bytes.
///
/// The inherited sync operation must make all appended bytes durable.
pub trait AppendIo: RepairIo {
    /// Writes a prefix of the buffer at EOF and returns the number of bytes written.
    ///
    /// A successful count cannot exceed the buffer length. An interrupted
    /// operation must leave the WAL unchanged so it can be retried.
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize>;
}

impl AppendIo for LockedWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        use std::io::{Seek, SeekFrom, Write};

        self.file.seek(SeekFrom::End(0))?;
        self.file.write(bytes)
    }
}
