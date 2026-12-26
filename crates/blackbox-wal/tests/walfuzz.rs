use blackbox_wal::{plan_repair, scan_recovery, RepairError, RepairIo, StorageError};
use std::io;

/// CRC-32C in its non-reflected form, so the reference shares no code with the library.
fn reference_crc(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(byte.reverse_bits()) << 24;
        for _ in 0..8 {
            let feedback = if crc >> 31 == 1 { 0x1edc_6f41 } else { 0 };
            crc = (crc << 1) ^ feedback;
        }
    }
    !crc.reverse_bits()
}

/// Builds a log and returns it with the header end followed by every frame end.
fn build_log(payloads: &[&[u8]]) -> (Vec<u8>, Vec<usize>) {
    let mut bytes = b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0".to_vec();
    let mut ends = vec![bytes.len()];
    for (index, payload) in payloads.iter().enumerate() {
        let mut body = u16::try_from(payload.len()).unwrap().to_le_bytes().to_vec();
        body.extend_from_slice(&7_u32.to_le_bytes());
        body.extend_from_slice(&(index as i64).to_le_bytes());
        body.extend_from_slice(payload);
        bytes.extend_from_slice(&reference_crc(&body).to_le_bytes());
        bytes.extend_from_slice(&body);
        ends.push(bytes.len());
    }
    (bytes, ends)
}

struct MemoryWal(Vec<u8>);

impl RepairIo for MemoryWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.0.clone())
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.0.truncate(len as usize);
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn refuses_a_flipped_payload_bit_in_the_middle_of_three_frames() {
    let (mut input, ends) = build_log(&[b"first", b"second", b"third"]);
    input[ends[1] + 18] ^= 1;
    let result = scan_recovery(&input);
    assert!(
        matches!(
            result,
            Err(StorageError::CorruptFrame { offset, .. }) if offset == ends[1] as u64
        ),
        "{result:?}"
    );
    let mut wal = MemoryWal(input.clone());
    let planned = plan_repair(&mut wal).map(|plan| plan.scan());
    assert_eq!(planned, result.map_err(RepairError::InvalidWal));
    assert_eq!(wal.0, input);
}
