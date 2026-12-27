#![deny(unsafe_code)]

mod frame;
mod hangup;
mod plan;
mod queue;
mod range;
mod reader;
mod segview;
mod server;
mod staging;
mod store;
mod sync;
mod traceview;
mod walview;

pub use frame::{decode_payload, encode_frame, IngestSample, SAMPLE_FRAME_LEN, SAMPLE_PAYLOAD_LEN};
pub use plan::preview_retention;
pub use queue::{FrameQueue, IngestGate};
pub use range::{stream_range, RangeError};
pub use reader::read_sample;
pub use segview::{inspect_segment, inspect_segment_json, SegmentInspectError};
pub use server::{serve_client, IngestConfig, IngestServer, StagingLimit};
pub use staging::{ClientStaging, StagingBudget};
pub use store::IngestStore;
pub use sync::SyncGate;
pub use traceview::{trace_cursor, trace_envelope, trace_points, trace_view};
pub use walview::{inspect_wal, inspect_wal_json, InspectError};
