use blackbox_cli::{IngestSample, IngestStore};
use blackbox_wal::{Sample, SeriesId};
use std::io::ErrorKind;

fn at(t_ns: i64) -> IngestSample {
    IngestSample {
        series: SeriesId(1),
        sample: Sample { t_ns, value: 0.0 },
    }
}

fn times(store: &IngestStore) -> Vec<i64> {
    store.accepted().iter().map(|r| r.sample.t_ns).collect()
}

#[test]
fn a_refused_batch_keeps_accepted_equal_to_the_log() {
    let dir = std::env::temp_dir().join(format!("blackbox-failed-append-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = IngestStore::open(&dir).unwrap();
    store.append(at(1)).unwrap();
    let error = store.append_buffered_batch(&[at(3), at(2)]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    store.append(at(4)).unwrap();
    let (before, confirmed) = (times(&store), store.confirmed_seq());
    drop(store);
    let after = times(&IngestStore::open(&dir).unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(before, [1, 3, 4]);
    assert_eq!(confirmed, 3);
    assert_eq!(after, [1, 3, 4]);
}
