# Crash-Consistency & Correctness Verification Matrix

> **Status:** Pre-implementation verification contract governing storage invariants, fault injection, and continuous integration gates.

## 1. Storage & Codec Invariant Matrix

| Invariant Domain | Failure / Edge Scenario | Required Engine Behavior | Proof Method |
| --- | --- | --- | --- |
| Torn-Tail Truncation | Power cut leaves `1..(17+N)` trailing bytes of an incomplete `.wal` frame at EOF. | Recovery truncates `.wal` cleanly to the byte offset of the last valid `CRC32C` frame and replays prior records. | Exhaustive byte-by-byte tail cut test (`0..256 B`) |
| Tail Bit-Rot Detection | Last `.wal` frame has complete byte length `18+N`, but payload or header bits flipped during crash. | `CRC32C` mismatch on the terminal frame triggers clean tail truncation without panicking. | Terminal frame single/multi-bit flip suite |
| Mid-Log Corruption | Checksum mismatch occurs at offset `O` followed by valid downstream frame magic/headers. | Recovery halts and returns `StorageError::CorruptFrame { offset: O, .. }` rather than silently dropping mid-stream history. | Mid-file bit-flip corruption harness |
| Segment Seal Crash | Crash occurs while writing `.seg.tmp` before atomic `rename` or directory `fsync`. | Startup deletes orphaned `.seg.tmp` artifacts and reconstructs all uncommitted samples from the retained `.wal`. | Syscall-boundary crash replay matrix |
| Segment Integrity | Bit rot alters `.seg` header, sparse index directory, footer magic, or compressed block payload. | `SegmentReader` rejects invalid header/footer digests on open and returns `CorruptFrame` on damaged block scans. | Fuzz-mutated `.seg` byte corpus |
| IEEE-754 Bit-Exactness | Stream mixes `+0.0`, `-0.0`, subnormals (`2^-1074`), `+/-Infinity`, and distinct quiet/signaling `NaN` bit payloads. | Gorilla-XOR decode reproduces identical `u64` bit patterns (`a.to_bits() == b.to_bits()`) for every sample. | Property-based `u64` bit-pattern round-trip |
| XOR Window Boundaries | Consecutive `f64` values exercise `0`, `31`, and `32+` leading zeros and `1..64`-bit meaningful XOR windows. | Encoder clamps leading-zero tags (`5`-bit max `31`) safely and never overflows `BitReader` slice bounds. | Boundary bit-window unit corpus |
| Delta-of-Delta Limits | Nanosecond timestamps jump across `0`, `[-63, 64]`, `[-255, 256]`, `[-2047, 2048]`, and `i64::MIN/MAX` spans. | Wrapping `i128`/checked delta math encodes the `68`-bit fallback tag without signed overflow panic. | Adversarial timestamp jump generator |
| `k`-Way Replay Order | Replay cursor merges `k` channels spanning multiple sealed `.seg` files and active in-memory head buffers. | Samples emit in strict monotonic `(t_ns, SeriesId)` total order with `O(k)` active heap footprint. | Multi-rate deterministic merge oracle |

## 2. Repro-First Defect Resolution Protocol

1. **Isolated Failing Reproduction:** Every storage, codec, index, or replay defect begins with an atomic commit adding a deterministic failing test that captures the exact corrupt byte sequence, bit-window edge, or crash boundary.

2. **Minimal Surgical Fix:** The subsequent atomic commit resolves the root cause without weakening checksum verification, widening unsafe blocks, or masking `StorageError` variants.

3. **Regression Permanence:** Reproduction cases remain permanently in the crate test suite or fuzz corpus so fixed bit-level regressions cannot recur silently.

## 3. Deterministic Fault-Injection I/O Rules

- **Injectable Filesystem Seam:** `blackbox-wal`, `blackbox-segment`, and `blackbox-engine` abstract file descriptors behind a deterministic storage I/O trait supporting in-memory fault simulation alongside OS files.

- **Unsynced Page Drop Simulation:** Simulated power loss discards any dirty write buffers appended after the most recent `fsync` barrier and optionally truncates the final unsynced write to a deterministic partial byte count.

- **Directory Durability Simulation:** Simulated crashes between `rename(".seg.tmp", ".seg")` and parent-directory `fsync` verify that recovery reconciles unpersisted directory entries without double-replaying or losing WAL records.

- **Seeded Reproducibility:** All randomized fault schedules and property generators accept an explicit `u64` seed and print the failing seed on assertion failure; wall-clock sleeps are prohibited in correctness tests.

## 4. Mandatory Continuous Integration Gates

| Gate | Command / Mechanism | Pass Criterion |
| --- | --- | --- |
| Formatting | `cargo fmt --all -- --check` | Zero formatting diffs across all workspace crates |
| Strict Lints | `cargo clippy --workspace --all-targets -- -D warnings` | Zero compiler or Clippy warnings; undocumented `unsafe` forbidden |
| Unit & Fault Suite | `cargo test --workspace --all-targets` | `100%` pass across WAL truncation, codec edge corpus, and replay tests |
| Zero-Copy Proof | Counting global allocator test harness on `SegmentReader` | `0` heap allocations after iterator initialization |
| Fuzz & Property Smoke | Bounded `proptest` / `cargo-fuzz` corpus replay in CI | Zero panics, out-of-bounds slices, or IEEE-754 bit mismatches |
