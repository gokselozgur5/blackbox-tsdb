# blackbox-tsdb

Crash-safe embedded time-series storage engine specification for high-rate robotics, flight control, and tactical edge telemetry in Rust.

> **Status:** Pre-implementation architecture specification. All workspace crates listed below define the planned storage engine boundary starting with `v0.1.0`.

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
