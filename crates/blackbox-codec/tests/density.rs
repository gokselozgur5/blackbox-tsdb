use std::io;

const HEADER_BYTES: usize = 2 * size_of::<u32>();

// Two little-endian bit lengths precede the separately byte-padded streams.
fn frame(timestamps: (u32, Vec<u8>), values: (u32, Vec<u8>)) -> Vec<u8> {
    [
        timestamps.0.to_le_bytes().as_slice(),
        values.0.to_le_bytes().as_slice(),
        &timestamps.1,
        &values.1,
    ]
    .concat()
}

fn streams(frame: &[u8]) -> io::Result<[(usize, &[u8]); 2]> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid density frame length");
    let (header, payload) = frame.split_at_checked(HEADER_BYTES).ok_or_else(invalid)?;
    let timestamp_bits = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
    let value_bits = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
    let (timestamps, values) = payload
        .split_at_checked(timestamp_bits.div_ceil(8))
        .ok_or_else(invalid)?;
    if values.len() != value_bits.div_ceil(8) {
        return Err(invalid());
    }
    Ok([(timestamp_bits, timestamps), (value_bits, values)])
}

#[test]
fn frame_includes_padding_and_rejects_length_mismatches() {
    let mut bytes = frame((9, vec![0xff, 0x80]), (1, vec![0x80]));
    assert_eq!(bytes, [9, 0, 0, 0, 1, 0, 0, 0, 0xff, 0x80, 0x80]);
    assert_eq!(
        streams(&bytes).unwrap(),
        [(9, &[0xff, 0x80][..]), (1, &[0x80][..])]
    );
    for end in 0..bytes.len() {
        assert_eq!(
            streams(&bytes[..end]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
    bytes.push(0);
    assert_eq!(
        streams(&bytes).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}
