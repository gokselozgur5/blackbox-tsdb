use blackbox_segment::scrub::{scrub, Region};

const ORIGINAL: &[u8] = include_bytes!("fixtures/segv1-two-series.bin");

fn flipped(offset: usize, mask: u8) -> Vec<u8> {
    let mut image = ORIGINAL.to_vec();
    image[offset] ^= mask;
    image
}

fn found(image: &[u8]) -> Vec<(Region, std::ops::Range<usize>)> {
    scrub(image)
        .into_iter()
        .map(|finding| (finding.region, finding.span))
        .collect()
}

#[test]
fn names_a_damaged_header() {
    assert_eq!(found(ORIGINAL), []);
    for offset in 0..32 {
        assert_eq!(found(&flipped(offset, 1)), [(Region::Header, 0..32)]);
    }
}

#[test]
fn names_a_damaged_directory() {
    let end = ORIGINAL.len() - 16;
    let found = found(&flipped(end - 64, 1));
    assert_eq!(found, [(Region::Directory, end - 64..end)]);
}
