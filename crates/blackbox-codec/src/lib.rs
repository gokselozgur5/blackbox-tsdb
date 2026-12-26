//! In-memory bitstream primitives.
#![forbid(unsafe_code)]

/// An owning writer that emits the selected low bits most significant bit first.
pub trait BitWriter {
    /// Append one bit.
    fn write_bit(&mut self, bit: bool) {
        self.write_bits(u64::from(bit), 1);
    }

    /// Append the low `bit_len` bits of `value`.
    ///
    /// An empty field leaves the stream unchanged.
    ///
    /// # Panics
    ///
    /// Panics if `bit_len` exceeds 64.
    fn write_bits(&mut self, value: u64, bit_len: u8);

    /// Consume the writer and return its bytes, with zero padding in the last byte.
    fn finish(self) -> Vec<u8>;
}

mod bitwrite;
pub use bitwrite::{VecBitWriter, WriteError};

mod bitread;
pub use bitread::{BitCheckpoint, BitReader, CheckpointError, SliceBitReader, StorageError};

mod delta;
pub use delta::{DeltaEncoder, DeltaError};

mod window;
pub use window::XorEncoder;

mod undelta;
pub use undelta::{DeltaDecoder, UndeltaError};

mod unwindow;
pub use unwindow::{UnwindowError, XorDecoder};

mod chunks;
pub use chunks::{decode_chunks, ChunkError};
