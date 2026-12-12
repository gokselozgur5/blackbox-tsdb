# v0.1.0 to v1.0.0 Engineering Roadmap

> **Status:** Pre-implementation delivery schedule mapping all eight milestones to workspace crates, requirement IDs, and objective completion proofs.

## 1. Milestone Scope & Definition of Done

| Milestone | Primary Crates | Architectural Deliverables | Objective Definition of Done |
| --- | --- | --- | --- |
| `v0.1.0 Crash-Safe WAL & Segment Framing` | `blackbox-wal` | Little-endian `.wal` header/frame writer, `CRC32C` verification, torn-tail truncation, and monotonic `SeriesId` catalog (`REQ-001`, `REQ-002`, `REQ-013`..`REQ-015`). | `100%` pass on `0..256 B` torn-tail cuts and mid-log bit-flip detection with zero unsafe UB. |
| `v0.2.0 Gorilla-XOR & Delta-of-Delta Codec` | `blackbox-codec` | `BitWriter`/`BitReader` primitives, `1/9/12/16/68`-bit delta-of-delta timestamp encoder, and IEEE-754 Gorilla-XOR float packer (`REQ-003`, `REQ-004`, `REQ-017`, `REQ-021`). | Bit-exact `u64` round-trip across `NaN`/subnormal/`-0.0` corpora and `<= 2.5 B/sample` on periodic streams. |
| `v0.3.0 Immutable Segments & Zero-Copy Queries` | `blackbox-segment`, `blackbox-engine` | Atomic `.seg` sealing, sparse min-max block directory, bounds-checked `mmap` slice readers, and inclusive range scans (`REQ-005`, `REQ-006`, `REQ-016`, `REQ-020`). | Counting-allocator proof showing `0` per-sample heap allocations and crash-safe `.seg.tmp` cleanup. |
| `v0.4.0 Deterministic Telemetry Replay & CLI` | `blackbox-engine`, `blackbox-cli` | Bounded min-heap `k`-way channel replay cursor, ring-buffer byte/age segment retention, and offline `.wal`/`.seg` inspector CLI (`REQ-007`, `REQ-008`, `REQ-019`). | Deterministic `(t_ns, SeriesId)` merge across sealed + head data within `<= 16 MiB` active memory ceiling. |
| `v0.5.0 Tag Inverted Index & Multi-Level LSM Compaction` | `blackbox-index`, `blackbox-engine` | Bitmap-compressed series tag posting lists, `key=value` and set label matchers, background multi-level segment compaction, and tombstone retention (`REQ-009`). | Sub-millisecond tag matcher resolution across `100k` series labels and leak-free tombstone reclamation. |
| `v0.6.0 Vectorized Aggregation, LTTB Downsampling & ASOF Joins` | `blackbox-query` | Columnar windowed rollups (`min`, `max`, `sum`, `count`), Largest-Triangle-Three-Buckets visual downsampling, and multi-rate backward `ASOF` joins (`REQ-010`, `REQ-011`, `REQ-022`). | `< 1.0 ms` p99 `10k`-sample scan/rollup latency, exact LTTB endpoint preservation, and multi-rate IMU/GNSS join proofs. |
| `v0.7.0 MCAP/CSV Bridges, Ingestion Daemon & Trace Explorer` | `blackbox-bridge`, `blackbox-cli` | Lossless robotics `MCAP`/`CSV` import-export adapters, framed TCP telemetry ingestion server, and terminal/WASM oscilloscope trace explorer (`REQ-012`). | Round-trip `MCAP -> blackbox-tsdb -> MCAP` sample parity and sustained `>= 1M samples/sec` buffered ingestion. |
| `v1.0.0 Fault-Injected Crash Proofs, Fuzzing & Production Release` | Workspace-wide | Simulated power-loss `fsync` fault-injection campaign, continuous `cargo-fuzz` bit-flip targets, `.wal`/`.seg` v1 binary format freeze, and `1.0.0` release (`REQ-013`..`REQ-022`). | Zero data-loss anomalies across `10,000+` seeded crash schedules, clean fuzz soak, and locked binary compatibility suite. |

## 2. Release Advancement Rules

- **Sequential Contract Gating:** Each milestone ships only after every mapped requirement ID passes unit, fault-injection, and Clippy (`-D warnings`) gates without regressions in earlier crates.

- **No Premature Format Drift:** Any pre-`v1.0.0` adjustment to `.wal` or `.seg` headers must bump the explicit `u16` format version field and update `docs/ARCHITECTURE.md` in the same pull request.

- **Format Freeze at `v1.0.0`:** Once `v1.0.0` is tagged, version `1` `.wal` and `.seg` binary files become backward-compatible fixtures verified on every CI run.
