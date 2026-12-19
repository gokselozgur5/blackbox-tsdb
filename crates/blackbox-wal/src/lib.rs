#![forbid(unsafe_code)]

mod crc32c;
mod frame;
mod header;
mod identity;
mod io;
mod recovery;
mod types;

pub use crc32c::crc32c;
pub use frame::{decode_sample, encode_sample, WalFrame};
pub use header::{WalHeader, WAL_HEADER_LEN};
pub use identity::{ChannelKey, ChannelKeyError};
pub use io::RepairIo;
pub use recovery::{scan_recovery, RecoveryAction, RecoveryScan};
pub use types::{Sample, SeriesId, StorageError};
