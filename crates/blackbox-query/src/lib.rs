//! Read-only queries over telemetry samples.
#![forbid(unsafe_code)]

pub mod aggregate;
pub mod asof;
pub mod asof_resume;
pub mod compensated;
pub mod lttb;
pub mod merge;
pub mod selection_scan;
pub mod series_rollup;
pub mod vector;
pub mod windows;
