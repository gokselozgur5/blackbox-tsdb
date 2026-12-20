struct Grammar<'a> {
    bytes: &'a [u8],
    valid: usize,
    pos: usize,
}

impl Grammar<'_> {
    fn read(&mut self, width: u8) -> u64 {
        let width = usize::from(width);
        assert!(self.pos + width <= self.valid, "truncated at {}", self.pos);
        let mut value = 0;
        for bit in self.pos..self.pos + width {
            value = (value << 1) | u64::from((self.bytes[bit / 8] >> (7 - bit % 8)) & 1);
        }
        self.pos += width;
        value
    }

    fn remaining(&self) -> usize {
        self.valid - self.pos
    }
}

fn read_change(grammar: &mut Grammar<'_>) -> (i64, usize) {
    let start = grammar.pos;
    let change = if grammar.read(1) == 0 {
        0
    } else if grammar.read(1) == 0 {
        grammar.read(7) as i64 - 63
    } else if grammar.read(1) == 0 {
        grammar.read(9) as i64 - 255
    } else if grammar.read(1) == 0 {
        grammar.read(12) as i64 - 2047
    } else {
        grammar.read(64) as i64
    };
    (change, grammar.pos - start)
}

fn shortest_width(change: i64) -> usize {
    match change {
        0 => 1,
        -63..=64 => 9,
        -255..=256 => 12,
        -2047..=2048 => 16,
        _ => 68,
    }
}

fn encode(timestamps: &[i64]) -> (Vec<u8>, usize) {
    let mut encoder = blackbox_codec::DeltaEncoder::default();
    for &timestamp in timestamps {
        encoder.push(timestamp).unwrap();
    }
    let valid = encoder.bit_len();
    (encoder.finish(), valid)
}

fn mismatch(timestamps: &[i64]) -> Option<String> {
    let (bytes, valid) = encode(timestamps);
    let decoded = decode(&bytes, valid);
    if decoded.len() != timestamps.len() {
        return Some(format!("decoded {} of {}", decoded.len(), timestamps.len()));
    }
    for (index, (&want, &(got, change, width))) in timestamps.iter().zip(&decoded).enumerate() {
        if got != want {
            return Some(format!("sample {index}: {got} != {want}"));
        }
        if index > 0 && width != shortest_width(change) {
            return Some(format!(
                "sample {index}: {width} > {}",
                shortest_width(change)
            ));
        }
    }
    None
}

fn retain_smallest(timestamps: &[i64]) {
    if mismatch(timestamps).is_none() {
        return;
    }
    for end in 1..=timestamps.len() {
        if let Some(detail) = mismatch(&timestamps[..end]) {
            panic!(
                "smallest mismatch at {end}: {:?} ({detail})",
                &timestamps[..end]
            );
        }
    }
}

fn decode(bytes: &[u8], valid: usize) -> Vec<(i64, i64, usize)> {
    let mut grammar = Grammar {
        bytes,
        valid,
        pos: 0,
    };
    let first = grammar.read(64) as i64;
    let mut out = vec![(first, 0, 64)];
    let (mut previous, mut delta) = (first, 0);
    while grammar.remaining() > 0 {
        let (change, width) = read_change(&mut grammar);
        delta = i64::try_from(i128::from(delta) + i128::from(change)).unwrap();
        previous = i64::try_from(i128::from(previous) + i128::from(delta)).unwrap();
        out.push((previous, change, width));
    }
    out
}

#[test]
fn reads_documented_fields_most_significant_bit_first() {
    let bytes = [0b1010_0000, 0b0101_0000];
    let mut grammar = Grammar {
        bytes: &bytes,
        valid: 12,
        pos: 0,
    };
    assert_eq!(grammar.read(1), 1);
    assert_eq!(grammar.read(2), 0b01);
    assert_eq!(grammar.read(9), 0b0_0000_0101);
}

#[test]
fn decodes_literal_canonical_bytes_without_the_production_reader() {
    let bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0x50, 0];
    assert_eq!(decode(&bytes, 74), vec![(0, 0, 64), (0, 0, 1), (1, 1, 9)]);
}

#[test]
fn traces_shortest_tag_at_every_signed_tier_transition() {
    let transitions = [
        -2048, -2047, -256, -255, -64, -63, -1, 0, 1, 64, 65, 256, 257, 2048, 2049,
    ];
    for change in transitions {
        let timestamps = [0, 2048, 4096 + change];
        let (bytes, valid) = encode(&timestamps);
        let decoded = decode(&bytes, valid);
        assert_eq!(decoded[2].0, timestamps[2], "change {change}");
        for (index, &(_, got, width)) in decoded.iter().enumerate().skip(1) {
            assert_eq!(width, shortest_width(got), "sample {index} change {got}");
        }
        retain_smallest(&timestamps);
    }
}

#[test]
fn independent_reference_flags_wider_than_required_output() {
    let mut timestamps = vec![-100];
    let mut delta = 0;
    for change in [0, 1, 64, 65, 256, 257, 2048, 2049] {
        delta += change;
        timestamps.push(*timestamps.last().unwrap() + delta);
    }
    timestamps.push(*timestamps.last().unwrap());
    retain_smallest(&timestamps);
    retain_smallest(&[0, 2048, 2048]);
    retain_smallest(&[0, 0, i64::MAX]);
    retain_smallest(&[i64::MIN, i64::MIN + 1, i64::MIN + 1]);

    let wider = [0, 0, 0, 0, 0, 0, 0, 0, 0x68, 0];
    let decoded = decode(&wider, 77);
    assert_eq!(
        decoded.iter().map(|row| row.0).collect::<Vec<_>>(),
        [0, 0, 1]
    );
    assert_ne!(decoded[2].2, shortest_width(decoded[2].1));
}
