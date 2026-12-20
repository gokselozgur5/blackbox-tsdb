use blackbox_codec::{
    decode_chunks, ChunkError, DeltaDecoder, DeltaEncoder, XorDecoder, XorEncoder,
};

#[test]
fn reconstructs_unequal_chunk_sizes_bit_for_bit() {
    let samples = [
        (-100, 0x7ff8_0000_0000_0001u64),
        (-95, 0x7ff8_0000_0000_0001),
        (20, 0x8000_0000_0000_0000),
        (21, 1),
        (4_000, 0x3ff0_0000_0000_0000),
    ];
    let mut timestamp_encoder = DeltaEncoder::default();
    let mut value_encoder = XorEncoder::default();
    for &(timestamp, bits) in &samples {
        timestamp_encoder.push(timestamp).unwrap();
        value_encoder.push(bits).unwrap();
    }
    let timestamp_bits = timestamp_encoder.bit_len();
    let value_bits = value_encoder.bit_len();
    let timestamp_bytes = timestamp_encoder.finish();
    let value_bytes = value_encoder.finish();
    assert_ne!(timestamp_bytes.len(), value_bytes.len());

    let mut scalar_timestamps = DeltaDecoder::new(&timestamp_bytes, timestamp_bits).unwrap();
    let mut scalar_values = XorDecoder::new(&value_bytes, value_bits).unwrap();
    let mut expected_timestamps = Vec::new();
    let mut expected_values = Vec::new();
    while let Some(timestamp) = scalar_timestamps.next_timestamp().unwrap() {
        expected_timestamps.push(timestamp);
        expected_values.push(scalar_values.next_bits().unwrap().unwrap());
    }
    assert_eq!(scalar_values.next_bits().unwrap(), None);

    let mut timestamps = vec![1, 2, 3];
    let mut values = vec![9];
    decode_chunks(
        &timestamp_bytes,
        timestamp_bits,
        &value_bytes,
        value_bits,
        &mut timestamps,
        &mut values,
    )
    .unwrap();
    assert_eq!(timestamps, expected_timestamps);
    assert_eq!(values, expected_values);
    assert_eq!(timestamps, samples.map(|(timestamp, _)| timestamp));
    assert_eq!(values, samples.map(|(_, bits)| bits));
    decode_chunks(
        &timestamp_bytes,
        timestamp_bits,
        &value_bytes,
        value_bits,
        &mut timestamps,
        &mut values,
    )
    .unwrap();
    assert_eq!(timestamps, expected_timestamps);
    assert_eq!(values, expected_values);
}

#[test]
fn rejects_unequal_column_counts_without_publishing() {
    let mut timestamp_encoder = DeltaEncoder::default();
    for timestamp in [1, 2, 3] {
        timestamp_encoder.push(timestamp).unwrap();
    }
    let mut value_encoder = XorEncoder::default();
    for bits in [1.0f64.to_bits(), 2.0f64.to_bits()] {
        value_encoder.push(bits).unwrap();
    }
    let timestamp_bits = timestamp_encoder.bit_len();
    let value_bits = value_encoder.bit_len();
    let timestamp_bytes = timestamp_encoder.finish();
    let value_bytes = value_encoder.finish();
    let mut timestamps = vec![7];
    let mut values = vec![8];
    let error = decode_chunks(
        &timestamp_bytes,
        timestamp_bits,
        &value_bytes,
        value_bits,
        &mut timestamps,
        &mut values,
    )
    .unwrap_err();
    assert_eq!(
        error,
        ChunkError::CountMismatch {
            timestamps: 3,
            values: 2
        }
    );
    assert_eq!(timestamps, vec![7]);
    assert_eq!(values, vec![8]);
}
