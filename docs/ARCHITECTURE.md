# Storage Engine Architecture & Binary Contracts

> **Status:** Pre-implementation architectural blueprint defining strict crate boundaries, on-disk framing, and public Rust traits.

## 1. Workspace Crate Dependency DAG

Arrows (`A --> B`) denote compile-time crate dependencies where `A` depends on `B`; cyclic dependencies are strictly prohibited.

```mermaid
flowchart TD
    CLI["blackbox-cli (Inspector, Verifier & Replay CLI)"] --> Bridge["blackbox-bridge (MCAP/CSV & Framed TCP Daemon)"]
    CLI --> Query["blackbox-query (Rollups, LTTB & ASOF Joins)"]
    CLI --> Engine["blackbox-engine (Head Buffers, Sealing & Compaction)"]
    Bridge --> Query
    Bridge --> Engine
    Query --> Engine
    Query --> Segment["blackbox-segment (Immutable .seg & Zero-Copy mmap)"]
    Engine --> Index["blackbox-index (Bitmap Tag Inverted Index)"]
    Engine --> Segment
    Engine --> WAL["blackbox-wal (CRC32C Append-Only Log & Catalog)"]
    Index --> Segment
    Segment --> Codec["blackbox-codec (Delta-of-Delta & Gorilla-XOR Bitstreams)"]
```

## 2. Non-Overlapping Crate Ownership Rules

| Crate | Exclusive Ownership Boundary | Forbidden Cross-Boundary Coupling |
| --- | --- | --- |
| `blackbox-wal` | Sequential `.wal` framing, `CRC32C` verification, torn-tail truncation, and catalog `SeriesId` persistence. | Must not import bit-packing codecs, `.seg` readers, or query operators. |
| `blackbox-codec` | Pure in-memory bit-level encoding/decoding (`BitWriter`, `BitReader`, delta-of-delta, Gorilla-XOR). | Must perform zero filesystem I/O, `mmap`, or thread synchronization. |
| `blackbox-segment` | Immutable `.seg` layout serialization, sparse time-range block directory, and bounds-checked slice views. | Must never mutate existing files or manage active WAL descriptors. |
| `blackbox-index` | Canonical tag dictionary, inverted bitmap posting lists, and boolean/set label matcher evaluation. | Must not execute floating-point aggregations or raw socket ingestion. |
| `blackbox-engine` | Write-path coordination (`WAL -> Head -> Seal`), atomic `.seg` publication, and LSM/ring retention policies. | Must delegate bit-level math to `blackbox-codec` and wire parsing to `blackbox-bridge`. |
| `blackbox-query` | Multi-channel `k`-way replay cursors, vectorized columnar rollups, LTTB downsampling, and `ASOF` joins. | Must treat segments as read-only snapshots without mutating storage state. |
| `blackbox-bridge` | External format adapters (`MCAP`, `CSV`) and framed TCP ingestion transport. | Must ingest exclusively through `blackbox-engine` public write APIs. |
| `blackbox-cli` | Command-line argument parsing, offline `.wal`/`.seg` diagnostics, and trace inspection entrypoints. | Must contain zero core storage or compression algorithms. |

## 3. Little-Endian Binary Framing Schema

| Structure | Byte Size | Little-Endian Layout & `CRC32C` Coverage |
| --- | --- | --- |
| `.wal` Header | `16 B` | `magic: *b"BWAL" (0..4)`, `version: u16 (4..6)`, `flags: u16 (6..8)`, `created_ns: i64 (8..16)` |
| `.wal` Frame | `18+N B` | `crc32c: u32 (0..4 over 4..18+N)`, `len: u16 (4..6)`, `series_id: u32 (6..10)`, `t_ns: i64 (10..18)`, `payload (18..18+N)` |
| `.wal` Seal Mark | `38..256 B` | A frame with `series_id` 0, `t_ns` 0 and a payload that is never 8 bytes: `magic: *b"SEAL" (0..4)`, `kind: u8` (1 begin, 2 committed, 3 aborted), 3 zero bytes, `image_len: u64 (8..16)`, `image_crc32c: u32 (16..20)`, then for begin only the destination file name (1..218 B UTF-8). An aborted mark may also follow the committed mark of the same image with only samples between them: that commit was not acknowledged, and its samples are unsealed again |
| `.seg` Header | `32 B` | `magic: *b"BSEG" (0..4)`, `ver: u16`, `flags: u16`, `min_t_ns: i64`, `max_t_ns: i64`, `blocks: u32`, `hdr_crc32c: u32` |
| `.seg` Block | `16+M B` | `block_crc32c: u32 (0..4)`, `series_id: u32 (4..8)`, `samples: u32 (8..12)`, `bit_len: u32 (12..16)`, `bitstream (16..16+M)` |
| `.seg` Index & Footer | `32*K+16 B` | `K` entries of `(series_id, count, min_t_ns, max_t_ns, offset, len)` followed by `(index_offset: u64, idx_crc32c: u32, *b"GESB")` |
| `<name>.seg.replaces` | `20+` B | `*b"BRP1"`, `output_len: u64`, `output_crc32c: u32`, one `(len: u64, crc32c: u32, name_len: u16, name)` per replaced image, then `crc32c: u32` of all bytes before it |
| `<name>.seg.retired` | `20 B` | `*b"BRT1"`, `image_len: u64`, `image_crc32c: u32`, then `crc32c: u32` of all bytes before it |

A `.retired` file says that retention removed the image of that length and checksum from the inventory.

It is written through `<name>.seg.retired.tmp`, synced, renamed and made durable with its directory before `expire` publishes the new inventory.

If one marker cannot be written, `expire` removes the markers it wrote and retires nothing.

The files that a retired compaction output still lists in `.replaces` are marked too.

`recover` leaves a marked file out of the inventory and queues it for cleanup; `range` and `plan` leave it out of their results.

Cleanup removes the segment first and the marker second, and a marker whose segment is gone is removed before its name is published again.

A marker for another image of the same name is ignored, and a damaged marker is an error.

`reopen` takes bytes without names and cannot read markers, so its caller must leave out the images for which `retired::is_retired` is true.

## 4. Locked Core Rust Types & Trait Contracts

```rust
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeriesId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample { pub t_ns: i64, pub value: f64 }

#[derive(Debug, PartialEq, Eq)]
pub enum StorageError {
    Io(std::io::ErrorKind),
    InvalidMagic,
    UnsupportedVersion(u16),
    CorruptFrame { offset: u64, expected_crc: u32, actual_crc: u32 },
    OutOfOrderTimestamp { series: SeriesId, prev_ns: i64, got_ns: i64 },
    BoundsViolation { offset: u64, len: usize },
}

pub trait BitWriter {
    fn write_bit(&mut self, bit: bool);
    fn write_bits(&mut self, value: u64, bit_len: u8);
    fn finish(self) -> Vec<u8>;
}

pub trait BitReader<'a> {
    fn read_bit(&mut self) -> Result<bool, StorageError>;
    fn read_bits(&mut self, bit_len: u8) -> Result<u64, StorageError>;
}

pub trait SegmentReader {
    type Iter<'a>: Iterator<Item = Result<Sample, StorageError>> where Self: 'a;
    fn scan_series(&self, series: SeriesId, start_ns: i64, end_ns: i64) -> Result<Self::Iter<'_>, StorageError>;
}
```
