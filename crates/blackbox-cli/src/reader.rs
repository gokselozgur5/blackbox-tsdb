use crate::frame::{decode_payload, IngestSample, SAMPLE_PAYLOAD_LEN};
use std::io::{self, Read};

/// Reads one complete length-prefixed sample, or `None` on a clean disconnect.
pub fn read_sample(input: &mut impl Read, buf: &mut Vec<u8>) -> io::Result<Option<IngestSample>> {
    loop {
        if buf.len() >= 4 {
            let len = u32::from_le_bytes(buf[..4].try_into().expect("length prefix"));
            if len != SAMPLE_PAYLOAD_LEN {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ingest frame length is not a sample payload",
                ));
            }
            let total = 4 + len as usize;
            if buf.len() >= total {
                let sample = decode_payload(&buf[4..total]).expect("checked sample payload");
                buf.drain(..total);
                return Ok(Some(sample));
            }
        }
        let mut tmp = [0; 64];
        let n = input.read(&mut tmp)?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&tmp[..n]);
    }
}
