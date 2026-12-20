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
