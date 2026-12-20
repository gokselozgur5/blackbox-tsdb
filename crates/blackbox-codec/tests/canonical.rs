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
