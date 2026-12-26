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
fn tells_footer_damage_from_directory_damage() {
    let end = ORIGINAL.len() - 16;
    let index = end - 64;
    for offset in end..ORIGINAL.len() {
        for mask in 1..=u8::MAX {
            let findings = found(&flipped(offset, mask));
            assert_eq!(findings, [(Region::Footer, end..ORIGINAL.len())]);
        }
    }
    for offset in index..end {
        for mask in 1..=u8::MAX {
            let findings = found(&flipped(offset, mask));
            assert_eq!(findings, [(Region::Directory, index..end)]);
        }
    }
}
