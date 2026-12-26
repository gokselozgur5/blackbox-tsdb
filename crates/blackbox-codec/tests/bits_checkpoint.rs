use blackbox_codec::{BitReader, CheckpointError, SliceBitReader};

static BLOCK: [u8; 4] = [0b1011_0110, 0b0101_1100, 0b1110_0010, 0b0110_1001];

fn suffix(reader: &mut SliceBitReader<'_>) -> [u64; 3] {
    [3, 11, 7].map(|width| reader.read_bits(width).unwrap())
}

#[test]
fn restore_replays_a_nonaligned_suffix() {
    let mut reader = SliceBitReader::new(&BLOCK, 32).unwrap();
    reader.read_bits(5).unwrap();
    let checkpoint = reader.checkpoint();
    let first = suffix(&mut reader);

    reader.restore(&checkpoint).unwrap();
    assert_eq!(reader.position(), 5);
    assert_eq!(suffix(&mut reader), first);
}

#[test]
fn restore_rejects_a_position_beyond_the_valid_bits() {
    let mut source = SliceBitReader::new(&BLOCK, 32).unwrap();
    source.read_bits(13).unwrap();
    let checkpoint = source.checkpoint();

    let mut short = SliceBitReader::new(&BLOCK, 10).unwrap();
    short.read_bits(2).unwrap();
    assert_eq!(
        short.restore(&checkpoint),
        Err(CheckpointError::BeyondValidBits {
            position: 13,
            valid_bits: 10,
        })
    );
    assert_eq!(short.position(), 2);
    assert_eq!(short.remaining_bits(), 8);
}

#[test]
fn restore_accepts_a_position_at_the_logical_end() {
    let mut reader = SliceBitReader::new(&BLOCK, 13).unwrap();
    reader.read_bits(13).unwrap();
    let checkpoint = reader.checkpoint();

    reader.restore(&checkpoint).unwrap();
    assert_eq!(reader.remaining_bits(), 0);
}

#[test]
fn restore_rejects_an_identical_copy_of_the_block() {
    let copy = BLOCK.to_vec();
    let mut source = SliceBitReader::new(&BLOCK, 32).unwrap();
    source.read_bits(13).unwrap();
    let checkpoint = source.checkpoint();

    let mut other = SliceBitReader::new(&copy, 32).unwrap();
    other.read_bits(2).unwrap();
    assert_eq!(
        other.restore(&checkpoint),
        Err(CheckpointError::ForeignBlock)
    );
    assert_eq!(other.position(), 2);
}

#[test]
fn restore_accepts_a_checkpoint_from_another_empty_slice() {
    let block = [0u8; 4];
    let checkpoint = SliceBitReader::new(&block[1..1], 0).unwrap().checkpoint();
    let mut reader = SliceBitReader::new(&block[3..3], 0).unwrap();

    assert_eq!(reader.restore(&checkpoint), Ok(()));
    assert_eq!(reader.position(), 0);
}

#[test]
fn restore_rejects_an_empty_checkpoint_on_a_non_empty_block() {
    let block = [0u8; 4];
    let checkpoint = SliceBitReader::new(&block[..0], 0).unwrap().checkpoint();
    let mut reader = SliceBitReader::new(&block, 32).unwrap();
    reader.read_bits(2).unwrap();

    assert_eq!(
        reader.restore(&checkpoint),
        Err(CheckpointError::ForeignBlock)
    );
    assert_eq!(reader.position(), 2);
}

#[test]
fn restore_rejects_a_non_empty_checkpoint_on_an_empty_slice() {
    let block = [0u8; 4];
    let checkpoint = SliceBitReader::new(&block, 32).unwrap().checkpoint();
    let mut reader = SliceBitReader::new(&block[..0], 0).unwrap();

    assert_eq!(
        reader.restore(&checkpoint),
        Err(CheckpointError::ForeignBlock)
    );
}
