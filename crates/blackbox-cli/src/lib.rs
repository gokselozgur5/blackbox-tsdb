#![forbid(unsafe_code)]

mod frame;
mod queue;
mod segview;
mod walview;

pub use frame::{decode_payload, encode_frame, IngestSample, SAMPLE_FRAME_LEN, SAMPLE_PAYLOAD_LEN};
pub use queue::{FrameQueue, IngestGate};
pub use segview::{inspect_segment, SegmentInspectError};
pub use walview::{inspect_wal, InspectError};
