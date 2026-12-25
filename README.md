# blackbox-tsdb

Crash-safe embedded time-series storage engine specification for high-rate robotics, flight control, and tactical edge telemetry in Rust.

> **Status:** Pre-implementation architecture specification. All workspace crates listed below define the planned storage engine boundary starting with `v0.1.0`.

[Open the hosted replay demo](https://gokselozgur.com/blackbox-tsdb-replay/)

## Specification Documents

| Document | Scope |
| --- | --- |
| [`docs/REQUIREMENTS.md`](docs/REQUIREMENTS.md) | Functional storage/query contracts (`REQ-001`..`REQ-012`), non-goals, durability, IEEE-754 fidelity, and resource budgets (`REQ-013`..`REQ-022`) |
| [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) | Acyclic workspace crate DAG, ownership boundaries, little-endian `.wal`/`.seg` headers, and locked core Rust traits |
| [`docs/VERIFICATION.md`](docs/VERIFICATION.md) | Torn-write truncation, `CRC32C` bit-rot refusal, `NaN`/subnormal round-trip invariants, fault-injected I/O rules, and CI gates |
| [`docs/ROADMAP.md`](docs/ROADMAP.md) | Eight-milestone delivery sequence (`v0.1.0`..`v1.0.0`), crate mapping, and objective Definition of Done criteria |

## Architectural Scope

Autonomous airframes and field robotics platforms emit continuous `1 Hz` to `10 kHz` sensor streams across IMU inertial samples, CAN-bus actuators, GNSS kinematics, and Cursor-on-Target (CoT) state frames.

General-purpose networked time-series databases exceed embedded memory budgets and risk silent file corruption under sudden power loss.

`blackbox-tsdb` specifies a single-process, zero-external-DB storage engine combining CRC32C-framed write-ahead logging, lossless IEEE-754 Gorilla-XOR block compression, memory-mapped segment scans, and deterministic multi-channel replay.

## Planned Workspace Crates

| Crate | Planned Responsibility | Target Milestone |
| --- | --- | --- |
| `blackbox-wal` | CRC32C-framed append-only write-ahead log, deterministic torn-write recovery, and monotonic channel catalog | `v0.1.0` |
| `blackbox-codec` | Variable-width delta-of-delta nanosecond timestamps and lossless IEEE-754 Gorilla-XOR float bit-packing | `v0.2.0` |
| `blackbox-segment` | Immutable `.seg` file layout, sparse min-max time index, and bounds-checked zero-copy `mmap` block readers | `v0.3.0` |
| `blackbox-engine` | Write path orchestration, bounded active head buffers, segment sealing, and ring-buffer retention compaction | `v0.3.0` - `v0.4.0` |
| `blackbox-cli` | Offline `.wal` / `.seg` frame inspector, integrity verifier, and deterministic multi-channel telemetry replay tool | `v0.4.0` |
| `blackbox-index` | Bitmap-compressed series tag inverted index and `key=value` / set-membership label matchers | `v0.5.0` |
| `blackbox-query` | Vectorized columnar rollups, LTTB visual downsampling, and multi-rate telemetry `ASOF` joins | `v0.6.0` |
| `blackbox-bridge` | Robotics `MCAP` / `CSV` import-export adapters and framed TCP telemetry ingestion daemon | `v0.7.0` |

## Storage Pipeline

```mermaid
flowchart LR
    Ingest["Telemetry Stream (10 kHz IMU / CAN / CoT)"] --> WAL["Append-Only WAL (CRC32C Framed)"]
    WAL --> Head["Bounded In-Memory Head Chunk"]
    Head --> Codec["Delta-of-Delta + Gorilla-XOR Encoder"]
    Codec --> Seg["Immutable Segment (.seg + Sparse Index)"]
    Seg --> Query["Zero-Copy mmap Range Scan & k-Way Replay"]
```

Every ingested sample is persisted to the active WAL frame before entering the in-memory head chunk so crash recovery replays uncommitted samples deterministically.

## Binary Framing & Compression Model

### 1. Write-Ahead Log Frame

```text
+------------+---------+----------------+-----------+-------------------+
| CRC32C (4) | len (2) | channel_id (4) | t_ns (8)  | payload (N bytes) |
+------------+---------+----------------+-----------+-------------------+
```

All integer headers are little-endian, and `CRC32C` covers `len | channel_id | t_ns | payload` to detect torn tail writes and media bit rot.

### 2. Timestamp Delta-of-Delta Packing

Monotonic nanosecond timestamps `t_n` within a block are encoded relative to block header `t_0` and initial delta `d_1 = t_1 - t_0` via `D_n = (t_n - t_{n-1}) - (t_{n-1} - t_{n-2})`:

| Range of `D_n` | Bit Tag | Payload Bits | Total Bits |
| --- | --- | --- | --- |
| `D_n == 0` | `0` | `0` | `1` |
| `[-63, 64]` | `10` | `7` | `9` |
| `[-255, 256]` | `110` | `9` | `12` |
| `[-2047, 2048]` | `1110` | `12` | `16` |
| Full `i64` fallback | `1111` | `64` | `68` |

### 3. IEEE-754 Gorilla-XOR Windowing

Each `f64` sample is mapped to raw bits (`u64::to_bits`) and XORed against the preceding sample `X_n = V_n ^ V_{n-1}`.

If `X_n == 0`, a single `0` bit is written; otherwise `10` reuses the previous leading/trailing zero window, while `11` emits a 5-bit leading-zero count, 6-bit meaningful bit length, and the significant XOR slice.

## Durability & Design Invariants

| Invariant | Specification Contract |
| --- | --- |
| Deterministic Torn-Tail Truncation | Recovery scans WAL frames sequentially and truncates cleanly at the first incomplete header or CRC32C mismatch at the log tail. |
| Mid-Log Corruption Refusal | Checksum mismatch followed by valid downstream frame bytes surfaces an explicit corruption error instead of silently dropping history. |
| Lossless IEEE-754 Round-Trip | Decompression restores bit-exact 64-bit IEEE-754 values, preserving `-0.0`, subnormals, `+/-Infinity`, and `NaN` bit payloads. |
| Bounded-Memory Ingestion | Active head chunk capacities and segment flush thresholds remain strictly bounded under sustained `10 kHz` sensor bursts. |
| Bounds-Checked Zero-Copy Reads | Memory-mapped `.seg` readers verify magic headers, block bounds, and CRC32C digests prior to yielding zero-allocation slice cursors. |
| Zero External DB Dependencies | Storage, indexing, and replay execute entirely in-process without external database daemons or C runtime dependencies. |

## Performance & Efficiency Targets

| Dimension | Design Target |
| --- | --- |
| Periodic Telemetry Footprint (`100 Hz` - `10 kHz`) | `<= 2.5 bytes/sample` combined (`t_ns` + `f64`) on steady periodic channels |
| Single-Thread Ingestion Throughput | `>= 1,000,000 samples/sec` across buffered WAL append and head chunk encoding |
| Sealed Segment Range Scan | `0` heap allocations per yielded sample after iterator setup |

## Milestone Roadmap

| Milestone | Planned Deliverables |
| --- | --- |
| `v0.1.0` Crash-Safe WAL & Segment Framing | CRC32C framed append-only write-ahead log, torn-write recovery, and monotonic channel catalog |
| `v0.2.0` Gorilla-XOR & Delta-of-Delta Codec | Bit-packed delta-of-delta nanosecond timestamps and IEEE-754 XOR floating-point block compression |
| `v0.3.0` Immutable Segments & Zero-Copy Queries | Sealed segment layout, sparse min-max time index, and zero-allocation time-range scan iterators |
| `v0.4.0` Deterministic Telemetry Replay & CLI | Multi-channel k-way merge replay cursor, ring-buffer retention compaction, and inspection CLI |
| `v0.5.0` Tag Inverted Index & Multi-Level LSM Compaction | Bitmap-compressed series tag index, label matchers, background segment compaction, and tombstone retention |
| `v0.6.0` Vectorized Aggregation, LTTB Downsampling & ASOF Joins | Zero-copy columnar rollups, Largest-Triangle-Three-Buckets visual downsampling, and multi-rate telemetry ASOF alignment |
| `v0.7.0` MCAP/CSV Bridges, Ingestion Daemon & Trace Explorer | Robotics MCAP/CSV import-export, framed TCP telemetry ingestion server, and TUI/WASM oscilloscope explorer |
| `v1.0.0` Fault-Injected Crash Proofs, Fuzzing & Production Release | Simulated power-loss fsync fault injection, bit-flip corruption fuzzing, format stability freeze, and 1.0 release |

## License

Released under the [MIT License](LICENSE).
