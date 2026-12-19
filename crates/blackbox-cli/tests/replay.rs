use blackbox_engine::engine::Engine;
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{
    error::Error,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime},
};

struct Fixture(PathBuf);

impl Fixture {
    fn create() -> io::Result<Self> {
        let timestamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        Self::create_at(timestamp)
    }

    fn create_at(timestamp: Duration) -> io::Result<Self> {
        static NEXT_SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let prefix = format!(
            "blackbox-replay-{}-{}",
            std::process::id(),
            timestamp.as_nanos()
        );
        Self::create_in(&std::env::temp_dir(), &prefix, &NEXT_SEQUENCE)
    }

    fn create_in(parent: &Path, prefix: &str, sequence: &AtomicUsize) -> io::Result<Self> {
        const MAX_ATTEMPTS: usize = 64;
        let builder = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        for _ in 0..MAX_ATTEMPTS {
            let suffix = sequence.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("{prefix}-{suffix}"));
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "replay fixture directory attempts exhausted",
        ))
    }

    fn ingest(
        &self,
        engine: &Engine,
        generation: i64,
        input: &[(SeriesId, Sample)],
    ) -> Result<(), Box<dyn Error>> {
        let path = self.0.join(format!("{generation}.wal"));
        let mut file = fs::File::options()
            .read(true)
            .append(true)
            .create_new(true)
            .open(path)?;
        let header = WalHeader {
            flags: 0,
            created_ns: generation,
        };
        file.write_all(&header.encode())?;
        let mut backend = LockedWal::lock(file)?;
        let mut wal = WalAppender::open(&mut backend).expect("open initialized WAL");
        for &(series, sample) in input {
            engine.append(&mut wal, series, sample)?;
        }
        Ok(())
    }
}

#[test]
fn fixtures_with_equal_timestamps_are_isolated() -> io::Result<()> {
    let timestamp = Duration::from_secs(1);
    let first = Fixture::create_at(timestamp)?;
    let first_sentinel = first.0.join("first");
    fs::write(&first_sentinel, b"first fixture")?;
    let second = Fixture::create_at(timestamp)?;
    let second_sentinel = second.0.join("second");
    fs::write(&second_sentinel, b"second fixture")?;

    assert_ne!(first.0, second.0);
    assert!(!second.0.join("first").try_exists()?);
    assert!(!first.0.join("second").try_exists()?);
    drop(second);
    assert!(!second_sentinel.try_exists()?);
    assert_eq!(fs::read(first_sentinel)?, b"first fixture");
    Ok(())
}

#[test]
fn fixture_skips_existing_entries_without_removing_them() -> io::Result<()> {
    let parent = Fixture::create()?;
    let stale_directory = parent.0.join("candidate-0");
    fs::create_dir(&stale_directory)?;
    let sentinel = stale_directory.join("sentinel");
    fs::write(&sentinel, b"existing directory")?;
    let stale_file = parent.0.join("candidate-1");
    fs::write(&stale_file, b"existing file")?;

    let sequence = AtomicUsize::new(0);
    let fixture = Fixture::create_in(&parent.0, "candidate", &sequence)?;
    let path = fixture.0.clone();
    assert_eq!(path, parent.0.join("candidate-2"));
    drop(fixture);

    assert!(!path.try_exists()?);
    assert_eq!(fs::read(sentinel)?.as_slice(), b"existing directory");
    assert_eq!(fs::read(stale_file)?.as_slice(), b"existing file");
    Ok(())
}

#[test]
fn fixture_reports_exhausted_directory_attempts() -> io::Result<()> {
    let parent = Fixture::create()?;
    for suffix in 0..64 {
        fs::create_dir(parent.0.join(format!("candidate-{suffix}")))?;
    }

    let sequence = AtomicUsize::new(0);
    let error = Fixture::create_in(&parent.0, "candidate", &sequence)
        .err()
        .expect("all permitted candidates are occupied");
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(sequence.load(Ordering::Relaxed), 64);
    Ok(())
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn segment_image(
    input: &[(SeriesId, Sample)],
) -> Result<Vec<u8>, blackbox_segment::blocks::BlockError> {
    use blackbox_segment::{
        blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
        directory::DirectoryEntry,
    };
    use blackbox_wal::crc32c;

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
        let block = encode_block(series_id, &samples)?;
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
    image.reserve_exact(directory.len() + 16);
    let index_offset = image.len() as u64;
    image.extend(&directory);
    image.extend(index_offset.to_le_bytes());
    image.extend(crc32c(&directory).to_le_bytes());
    image.extend(b"GESB");
    Ok(image)
}

fn row(series: u32, timestamp: i64, value: f64) -> [u8; 20] {
    let mut bytes = [0; 20];
    bytes[..4].copy_from_slice(&series.to_le_bytes());
    bytes[4..12].copy_from_slice(&timestamp.to_le_bytes());
    bytes[12..].copy_from_slice(&value.to_bits().to_le_bytes());
    bytes
}

fn merged_snapshot(
    snapshot: &blackbox_engine::snapshot::Snapshot,
    channels: u32,
) -> Result<
    impl Iterator<
        Item = Result<blackbox_query::merge::MergedSample, blackbox_engine::snapshot::ScanError>,
    >,
    blackbox_engine::snapshot::ScanError,
> {
    use blackbox_engine::snapshot::ScanError;
    use blackbox_segment::blocks::{Sample as BlockSample, SeriesId as BlockSeries};

    let mut sources = Vec::new();
    for id in (0..channels).rev() {
        let samples = snapshot.scan(SeriesId(id), i64::MIN, i64::MAX)?;
        let cursor = samples.into_iter().map(|sample| {
            Ok::<_, ScanError>(BlockSample {
                t_ns: sample.t_ns,
                value: sample.value,
            })
        });
        sources.push((BlockSeries(id), cursor));
    }
    blackbox_query::merge::merge(sources)
}

fn assert_replay(
    snapshot: &blackbox_engine::snapshot::Snapshot,
    channels: u32,
    input: &[(SeriesId, Sample)],
    stage: &str,
) -> Result<(), Box<dyn Error>> {
    let mut ordered = input.to_vec();
    ordered.sort_by_key(|(series, sample)| (sample.t_ns, *series));
    let mut previous = None;
    for pass in 0..3 {
        let mut merged = merged_snapshot(snapshot, channels)?;
        let mut digest = 0xcbf2_9ce4_8422_2325_u64;
        for (index, &(id, sample)) in ordered.iter().enumerate() {
            let actual = merged
                .next()
                .transpose()?
                .map(|(id, sample)| row(id.0, sample.t_ns, sample.value));
            assert_eq!(actual, Some(row(id.0, sample.t_ns, sample.value)),
                "{stage}, pass {pass}, row {index}, expected input {id:?} {sample:?} (bits {:016x})", sample.value.to_bits());
            for byte in actual.unwrap() {
                digest = (digest ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        let extra = merged.next().transpose()?;
        assert!(
            extra.is_none(),
            "{stage}, pass {pass}, first extra row {}: {extra:?}",
            ordered.len()
        );
        assert_eq!(
            *previous.get_or_insert(digest),
            digest,
            "{stage}, pass {pass}"
        );
    }
    Ok(())
}

fn generation_input(generation: i64, channels: u32) -> Vec<(SeriesId, Sample)> {
    // Adjacent generations share an endpoint. Preserve distinct bit patterns
    // when the same series and timestamp appear on both sides of a rotation.
    let mut input = Vec::new();
    for offset in 0..=1 {
        for id in (0..channels).rev() {
            let bits = if offset == 0 {
                0x8000_0000_0000_0000 | u64::from(id)
            } else {
                0x7ff8_0000_0000_0000 | u64::from(id)
            };
            input.push((
                SeriesId(id),
                Sample {
                    t_ns: generation + offset,
                    value: f64::from_bits(bits),
                },
            ));
        }
    }
    input
}

#[test]
fn replay_is_stable_across_rotation_and_expiry() -> Result<(), Box<dyn Error>> {
    use blackbox_engine::retention::RetentionPolicy;

    let fixture = Fixture::create()?;
    let engine = Engine::new(Default::default());
    let channels = 4;
    let oldest = generation_input(0, channels);
    let newer = generation_input(1, channels);
    let tail = generation_input(2, channels);
    let old_path = fixture.0.join("old.seg");
    fixture.ingest(&engine, 0, &oldest)?;
    let before_rotation = engine.snapshot()?;
    engine.seal_file(&old_path, segment_image(&oldest)?)?;
    assert_replay(&before_rotation, channels, &oldest, "pinned head")?;
    drop(before_rotation);
    assert_replay(&engine.snapshot()?, channels, &oldest, "published head")?;

    fixture.ingest(&engine, 1, &newer)?;
    engine.seal_file(&fixture.0.join("new.seg"), segment_image(&newer)?)?;
    fixture.ingest(&engine, 2, &tail)?;
    let before_expiry = engine.snapshot()?;
    let retained = [newer, tail].concat();
    let all = [oldest, retained.clone()].concat();
    let policy = RetentionPolicy {
        max_age_ns: Some(1),
        max_bytes: None,
    };
    assert_eq!(engine.expire(policy, 2)?, 0, "inclusive age boundary");
    assert_replay(&before_expiry, channels, &all, "before expiry")?;
    assert_eq!(engine.expire(policy, 3)?, 1);
    assert_replay(&engine.snapshot()?, channels, &retained, "after expiry")?;
    engine.retry_retired()?;
    assert!(old_path.try_exists()?);
    assert_replay(&before_expiry, channels, &all, "pinned before expiry")?;
    drop(before_expiry);
    engine.retry_retired()?;
    assert!(!old_path.try_exists()?);
    assert_replay(&engine.snapshot()?, channels, &retained, "after unlink")?;
    Ok(())
}

struct ObservedSeal<F>(blackbox_engine::seal::FileSeal, F);

impl<F: FnMut()> blackbox_engine::seal::SealStorage for ObservedSeal<F> {
    fn destination(
        &mut self,
        expected: &[u8],
    ) -> std::io::Result<blackbox_engine::seal::Destination> {
        (self.1)();
        self.0.destination(expected)
    }

    fn temporary(&mut self) -> std::io::Result<&mut dyn Write> {
        self.0.temporary()
    }

    fn sync_file(&mut self) -> std::io::Result<()> {
        self.0.sync_file()
    }

    fn rename(&mut self) -> std::io::Result<()> {
        self.0.rename()
    }

    fn sync_directory(&mut self) -> std::io::Result<()> {
        self.0.sync_directory()
    }
}

#[test]
fn replay_of_256_channels_stays_within_the_ingestion_budget() -> Result<(), Box<dyn Error>> {
    use blackbox_engine::{head::Head, seal::FileSeal};
    use std::mem::size_of;

    const LIMIT: usize = 16 * 1024 * 1024;
    const CHANNELS: u32 = 256;
    const CAPACITY: usize = 1920;
    let fixture = Fixture::create()?;
    let observer = Head::with_buffer_limit(CHANNELS as usize, CAPACITY, LIMIT);
    let engine = Engine::new(observer.clone());
    let first = generation_input(0, CHANNELS);
    let second = generation_input(1, CHANNELS);
    let one_head = CHANNELS as usize * CAPACITY * size_of::<Sample>();

    fixture.ingest(&engine, 0, &first)?;
    let pinned = engine.snapshot()?;
    engine.seal_file(&fixture.0.join("first.seg"), segment_image(&first)?)?;
    assert_eq!(observer.reserved_buffer_bytes(), one_head);
    fixture.ingest(&engine, 1, &second)?;
    assert_eq!(observer.reserved_buffer_bytes(), 2 * one_head);

    let all: Vec<_> = first.iter().chain(&second).copied().collect();
    assert_replay(&engine.snapshot()?, CHANNELS, &all, "sealed and active")?;

    let image = segment_image(&second)?;
    let pending_bytes = image.capacity();
    let mut peak = 0;
    let mut storage = ObservedSeal(FileSeal::new(fixture.0.join("second.seg")), || {
        peak = observer.reserved_buffer_bytes();
    });
    engine.seal(&mut storage, image)?;
    eprintln!("Peak ingestion reservation: {peak} bytes (limit {LIMIT} bytes)");
    assert_eq!(peak, 2 * one_head + pending_bytes);
    assert!(peak <= LIMIT);
    assert_replay(&pinned, CHANNELS, &first, "pinned head under budget")?;
    assert_eq!(observer.reserved_buffer_bytes(), one_head);
    drop(pinned);
    assert_eq!(observer.reserved_buffer_bytes(), 0);

    assert_replay(
        &engine.snapshot()?,
        CHANNELS,
        &all,
        "both generations sealed",
    )?;
    Ok(())
}
