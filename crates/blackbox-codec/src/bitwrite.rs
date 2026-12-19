use crate::BitWriter;

#[derive(Debug, PartialEq, Eq)]
enum WriteError {
    InvalidWidth,
    InsufficientCapacity,
}

/// An in-memory bit writer. The first bit occupies the high bit of the first byte.
#[derive(Debug, Default)]
pub struct VecBitWriter {
    bytes: Vec<u8>,
    cursor: usize,
}

impl BitWriter for VecBitWriter {
    fn write_bits(&mut self, value: u64, bit_len: u8) {
        let end = field_end(self.cursor, bit_len).expect("invalid bit field");
        self.bytes.resize(end.div_ceil(8), 0);
        self.cursor = pack(&mut self.bytes, self.cursor, value, bit_len)
            .expect("resized buffer must fit the field");
    }
    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

fn field_end(cursor: usize, bit_len: u8) -> Result<usize, WriteError> {
    if bit_len > 64 {
        return Err(WriteError::InvalidWidth);
    }
    let end = cursor.checked_add(usize::from(bit_len));
    end.ok_or(WriteError::InsufficientCapacity)
}

fn pack(bytes: &mut [u8], cursor: usize, value: u64, width: u8) -> Result<usize, WriteError> {
    let end = field_end(cursor, width)?;
    if end.div_ceil(8) > bytes.len() {
        return Err(WriteError::InsufficientCapacity);
    }
    for (position, shift) in (cursor..end).zip((0..width).rev()) {
        let mask = 0x80 >> (position % 8);
        let bit = (value >> shift) as u8 & 1;
        bytes[position / 8] = (bytes[position / 8] & !mask) | (bit * mask);
    }
    Ok(end)
}
