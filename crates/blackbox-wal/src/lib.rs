#![forbid(unsafe_code)]

mod crc32c;
mod types;

pub use crc32c::crc32c;
pub use types::{Sample, SeriesId, StorageError};
