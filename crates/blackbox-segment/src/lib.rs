//! In-memory serialization for immutable segment blocks.
#![forbid(unsafe_code)]

pub mod block_budget;
pub mod blocks;
mod cursor;
pub mod directory;
pub mod footer;
pub mod prune;
pub mod scrub;
pub mod views;
