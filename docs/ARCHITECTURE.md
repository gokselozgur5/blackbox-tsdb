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
