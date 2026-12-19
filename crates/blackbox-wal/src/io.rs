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
