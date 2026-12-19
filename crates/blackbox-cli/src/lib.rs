#![forbid(unsafe_code)]

mod walview;

pub use walview::{inspect_wal, InspectError};
