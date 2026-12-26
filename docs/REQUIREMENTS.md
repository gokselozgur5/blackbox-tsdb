# Storage & Query Requirements Specification

> **Status:** Pre-implementation specification locking functional, durability, and resource contracts prior to `v0.1.0` crate development.

## 1. Functional Storage & Query Requirements (`REQ-001` .. `REQ-012`)

| ID | Category | Specification Contract | Target |
| --- | --- | --- | --- |
| `REQ-001` | Catalog | Assign deterministic monotonic `SeriesId` (`u32`) handles to named telemetry channels and tag sets. | `v0.1.0` |
| `REQ-002` | WAL Append | Persist every accepted sample in a little-endian CRC32C-framed write-ahead log record before returning success. | `v0.1.0` |
| `REQ-003` | Timestamp Codec | Compress monotonic nanosecond timestamps (`i64`) with variable-width delta-of-delta bit tags (`1`, `9`, `12`, `16`, `68` bits). | `v0.2.0` |
| `REQ-004` | Float Codec | Compress IEEE-754 `f64` payloads via Gorilla-XOR leading/trailing zero window reuse without precision loss. | `v0.2.0` |
| `REQ-005` | Immutable Segments | Flush bounded in-memory head chunks into immutable `.seg` files containing block payloads, sparse min-max index, and footer digest. | `v0.3.0` |
| `REQ-006` | Range Scans | Execute inclusive `[start_ns, end_ns]` time-range queries by pruning non-overlapping blocks through the sparse segment index. | `v0.3.0` |
| `REQ-007` | Deterministic Replay | Merge `k` channels in strict `(timestamp_ns, series_id)` order using a bounded min-heap replay cursor. | `v0.4.0` |
| `REQ-008` | Ring Retention | Enforce configurable byte and age budgets by unlinking expired sealed segments atomically. | `v0.4.0` |
| `REQ-009` | Tag Inverted Index | Resolve `key=value` and set-membership label matchers against bitmap-compressed posting lists and compacted segments. | `v0.5.0` |
| `REQ-010` | Vectorized Rollups | Compute windowed `min`, `max`, `sum`, `count`, and LTTB visual downsampling directly over decoded columnar blocks. | `v0.6.0` |
| `REQ-011` | ASOF Alignment | Align asynchronous multi-rate telemetry streams (such as `400 Hz` IMU with `10 Hz` GNSS) using backward `ASOF` timestamp joins. | `v0.6.0` |
| `REQ-012` | Telemetry Bridges | Import and export robotics `MCAP` and `CSV` recordings alongside framed TCP ingestion and offline trace inspection. | `v0.7.0` |

## 2. Explicit Architectural Non-Goals

- **No Distributed Consensus:** `blackbox-tsdb` is an embedded single-node engine and excludes Raft or Paxos cluster replication.

- **No General-Purpose SQL Engine:** Query execution targets deterministic time-range scans, tag matchers, rollups, LTTB, and `ASOF` joins rather than arbitrary relational joins.

- **No In-Place Block Mutation:** Sealed `.seg` blocks are strictly write-once; retention and compaction operate exclusively by creating new segments or unlinking expired files.

- **No External Runtime Daemons:** All storage, indexing, and recovery logic executes in-process in Rust without external C/C++ database libraries.

## 3. Durability, Bit-Exactness & Resource Budgets (`REQ-013` .. `REQ-022`)

| ID | Category | Non-Functional Invariant & Budget | Verification Gate |
| --- | --- | --- | --- |
| `REQ-013` | Fsync Discipline | Support configurable immediate `fsync` and bounded-interval group commit policies on active `.wal` descriptors. | Fault-injected power-loss suite |
| `REQ-014` | Torn-Tail Recovery | Truncate incomplete tail headers or tail `CRC32C` mismatches deterministically to the last valid frame boundary. Recovery refuses instead when its bounded downstream search cannot check every candidate in a tail that parses as many overlapping non-zero frames. | Byte-by-byte tail truncation matrix |
| `REQ-015` | Bit-Rot Refusal | Return `StorageError::CorruptFrame` when a checksum mismatch precedes valid downstream bytes instead of dropping data. | Mid-file single-bit flip test |
| `REQ-016` | Atomic Segment Seal | Write `.seg.tmp`, `fsync` file data, atomically `rename` to `.seg`, and `fsync` the parent directory before advancing WAL checkpoints. | Crash-between-syscalls replay test |
| `REQ-017` | IEEE-754 Fidelity | Preserve bit-exact `u64` payloads (`f64::to_bits`) across `-0.0`, subnormals, `+/-Infinity`, and distinct `NaN` patterns. | Exhaustive IEEE-754 edge corpus |
| `REQ-018` | Timestamp Ordering | Enforce monotonic `i64` nanosecond progression per series block and return `StorageError::OutOfOrderTimestamp` on violation. | Monotonic boundary unit tests |
| `REQ-019` | Memory Ceiling | Bound active in-memory head buffers and flush queues to a configurable ceiling (`<= 16 MiB` default across `256` channels). | Sustained `10 kHz` soak benchmark |
| `REQ-020` | Zero-Copy Scans | Guarantee `0` per-sample heap allocations during sealed `.seg` range iteration after cursor construction. | Custom allocator counting harness |
| `REQ-021` | Storage Density | Achieve `<= 2.5 bytes/sample` combined (`t_ns` + `f64`) on periodic `100 Hz` to `10 kHz` inertial and actuator streams. | Corpus compression ratio gate |
| `REQ-022` | Throughput & Latency | Sustain `>= 1,000,000 samples/sec` buffered single-thread ingestion and `< 1.0 ms` p99 latency for indexed `10k`-sample scans. | Criterion regression benchmark |
