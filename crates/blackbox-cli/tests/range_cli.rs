use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
};
use blackbox_wal::{crc32c, encode_sample, Sample, SeriesId, WalHeader};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Fixture(PathBuf);

impl Fixture {
    fn create() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "blackbox-range-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_wal(path: &Path, samples: &[(SeriesId, Sample)]) {
    let mut bytes = WalHeader {
        flags: 0,
        created_ns: 0,
    }
    .encode()
    .to_vec();
    for &(series, sample) in samples {
        bytes.extend(encode_sample(series, sample, bytes.len() as u64).unwrap());
    }
    fs::write(path, bytes).unwrap();
}

fn write_segment(path: &Path, input: &[(SeriesId, Sample)]) {
    let mut series = std::collections::BTreeMap::<_, Vec<_>>::new();
    for &(id, sample) in input {
        series
            .entry(BlockSeries(id.0))
            .or_default()
            .push(BlockSample {
                t_ns: sample.t_ns,
                value: sample.value,
            });
    }
    let min = input.iter().map(|(_, sample)| sample.t_ns).min().unwrap();
    let max = input.iter().map(|(_, sample)| sample.t_ns).max().unwrap();
    let mut image = b"BSEG\x01\x00\x00\x00".to_vec();
    image.extend(min.to_le_bytes());
    image.extend(max.to_le_bytes());
    image.extend((series.len() as u32).to_le_bytes());
    image.extend(crc32c(&image).to_le_bytes());
    let mut directory = Vec::new();
    for (series_id, samples) in series {
        let block = encode_block(series_id, &samples).unwrap();
        let entry = DirectoryEntry {
            series_id,
            sample_count: samples.len() as u32,
            min_t_ns: samples[0].t_ns,
            max_t_ns: samples.last().unwrap().t_ns,
            offset: image.len() as u32,
            len: block.len() as u32,
        };
        image.extend(block);
        directory.extend(entry.to_bytes());
    }
    let index_offset = image.len() as u64;
    image.extend(&directory);
    image.extend(index_offset.to_le_bytes());
    image.extend(crc32c(&directory).to_le_bytes());
    image.extend(b"GESB");
    fs::write(path, image).unwrap();
}
