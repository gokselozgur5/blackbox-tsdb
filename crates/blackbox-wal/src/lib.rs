#![forbid(unsafe_code)]

mod crc32c;
mod header;
mod identity;
mod types;

pub use crc32c::crc32c;
pub use header::{WalHeader, WAL_HEADER_LEN};
pub use identity::{ChannelKey, ChannelKeyError};
pub use types::{Sample, SeriesId, StorageError};
