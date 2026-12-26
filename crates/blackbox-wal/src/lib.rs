#![forbid(unsafe_code)]

mod append;
mod catalog;
mod catalog_record;
mod crc32c;
mod filesystem;
mod frame;
mod group;
mod header;
mod identity;
mod ids;
mod io;
mod recovery;
mod seal_mark;
mod types;

pub use append::{AppendError, BatchError, WalAppender};
pub use catalog::{CatalogError, SeriesCatalog};
pub use crc32c::crc32c;
pub use filesystem::{
    CallResult, CallSequence, InjectedFault, RecordedCall, RecordingIo, ReplayError, ReplayIo,
    StorageCall,
};
pub use frame::{decode_sample, encode_sample, WalFrame};
pub use group::{GroupError, GroupTicket, WalGroup};
pub use header::{WalHeader, WAL_HEADER_LEN};
pub use identity::{ChannelKey, ChannelKeyError};
pub use ids::{SeriesIdExhausted, SeriesRegistry};
pub use io::{AppendIo, LockedWal, RepairIo};
pub use recovery::{
    plan_repair, scan_recovery, RecoveryAction, RecoveryScan, RepairError, RepairPlan,
};
pub use seal_mark::{decode_record, MarkKind, SealMark, WalRecord};
pub use types::{Sample, SeriesId, StorageError};
