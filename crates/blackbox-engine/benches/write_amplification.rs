use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
};

fn encode_entry(block: &[(i64, f64)], offset: u32) -> (DirectoryEntry, Vec<u8>) {
    let series_id = BlockSeries(3);
    let samples: Vec<_> = block
        .iter()
        .map(|&(t_ns, value)| BlockSample { t_ns, value })
        .collect();
    let encoded = encode_block(series_id, &samples).unwrap();
    (
        DirectoryEntry {
            series_id,
            sample_count: block.len() as u32,
            min_t_ns: block.first().unwrap().0,
            max_t_ns: block.last().unwrap().0,
            offset,
            len: encoded.len() as u32,
        },
        encoded,
    )
}

fn report_header() {
    let target = format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS);
    let build_flags = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    println!("target: {target}");
    println!("build_flags: {build_flags}");
}

#[test]
fn reports_target_and_build_flags() {
    let _ = encode_entry(&[(1, 1.0)], 32);
    report_header();
}
