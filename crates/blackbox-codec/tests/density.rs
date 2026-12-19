use blackbox_codec::{DeltaDecoder, DeltaEncoder, XorDecoder, XorEncoder};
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

fn encode(samples: &[(i64, f64)]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut timestamps = DeltaEncoder::default();
    let mut values = XorEncoder::default();
    for &(timestamp, value) in samples {
        timestamps.push(timestamp)?;
        values.push(value.to_bits())?;
    }
    Ok(frame(
        (timestamps.bit_len().try_into()?, timestamps.finish()),
        (values.bit_len().try_into()?, values.finish()),
    ))
}

fn assert_round_trip(
    bytes: &[u8],
    samples: &[(i64, f64)],
) -> Result<(), Box<dyn std::error::Error>> {
    let [(timestamp_bits, timestamps), (value_bits, values)] = streams(bytes)?;
    let mut timestamps = DeltaDecoder::new(timestamps, timestamp_bits)?;
    let mut values = XorDecoder::new(values, value_bits)?;
    for (index, &(timestamp, value)) in samples.iter().enumerate() {
        assert_eq!(
            timestamps.next_timestamp()?,
            Some(timestamp),
            "sample {index}"
        );
        assert_eq!(values.next_bits()?, Some(value.to_bits()), "sample {index}");
    }
    assert_eq!(timestamps.next_timestamp()?, None);
    assert_eq!(values.next_bits()?, None);
    Ok(())
}

#[test]
fn framed_codecs_handle_empty_and_single_sample_streams() -> Result<(), Box<dyn std::error::Error>>
{
    for samples in [&[][..], &[(-1, -0.0)][..]] {
        let bytes = encode(samples)?;
        assert_eq!(bytes.len(), HEADER_BYTES + samples.len() * 16);
        assert_round_trip(&bytes, samples)?;
    }
    Ok(())
}

fn check_density(
    workload: &str,
    signal: impl Fn(i64, i64) -> f64,
) -> Result<(), Box<dyn std::error::Error>> {
    let compiler = std::process::Command::new(option_env!("RUSTC").unwrap_or("rustc"))
        .arg("--version")
        .output()?;
    assert!(compiler.status.success(), "rustc --version failed");
    println!("compiler={}", std::str::from_utf8(&compiler.stdout)?.trim());
    println!(
        "target={}-{} warmup=0",
        std::env::consts::ARCH,
        std::env::consts::OS
    );
    let mut within_limit = true;
    for hz in [100, 1_000, 10_000] {
        let samples: Vec<_> = (0..4 * hz)
            .map(|i| (i * (1_000_000_000 / hz), signal(i, hz)))
            .collect();
        let bytes = encode(&samples)?;
        let [(_, timestamps), (_, values)] = streams(&bytes)?;
        println!(
            "{workload} rate={hz} Hz samples={} header={HEADER_BYTES} B timestamps={} B values={} B total={} B",
            samples.len(), timestamps.len(), values.len(), bytes.len()
        );
        assert_round_trip(&bytes, &samples)?;
        within_limit &= 2 * bytes.len() <= 5 * samples.len();
    }
    assert!(within_limit, "{workload} exceeded 2.5 bytes/sample");
    Ok(())
}

#[test]
fn periodic_inertial_density() -> Result<(), Box<dyn std::error::Error>> {
    // A one-second vertical acceleration cycle, 0.75 to 1.25 g.
    // Quantization is 1/1024 g, about 0.96 cm/s² per count.
    check_density("vertical acceleration", |i, hz| {
        let distance = (i % hz - hz / 2).abs();
        (768 + distance * 1024 / hz) as f64 / 1024.0
    })
}

// The density limit applies to these quantized workloads. Arbitrary binary64
// inputs still round-trip losslessly, with density dependent on the input.
#[test]
fn periodic_actuator_density() -> Result<(), Box<dyn std::error::Error>> {
    // A two-second position command with ramps and dwells, spanning 65% to
    // 85% of full travel at a resolution of 1/16 percentage point.
    check_density("actuator position command", |i, hz| {
        let phase = i % (2 * hz);
        let ramp = (phase.min(2 * hz - phase) - hz / 4).clamp(0, hz / 2);
        (65 * 16 + ramp * (40 * 16) / hz) as f64 / 16.0
    })
}
