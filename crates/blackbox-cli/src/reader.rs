use crate::frame::{decode_payload, IngestSample, SAMPLE_PAYLOAD_LEN};
use crate::staging::ClientStaging;
use std::io::{self, Read};
use std::net::TcpStream;
use std::time::Duration;

/// Reads one complete length-prefixed sample, or `None` on a clean disconnect.
pub fn read_sample(input: &mut impl Read, buf: &mut Vec<u8>) -> io::Result<Option<IngestSample>> {
    read_sample_with(input, buf, None)
}

/// Reads one sample while charging received bytes to a client reservation.
pub(crate) fn read_sample_staged(
    input: &mut TcpStream,
    buf: &mut Vec<u8>,
    staging: &ClientStaging,
) -> io::Result<Option<IngestSample>> {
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
        if fill_staged(input, buf, staging)? == 0 {
            return Ok(None);
        }
    }
}

fn read_sample_with(
    input: &mut impl Read,
    buf: &mut Vec<u8>,
    staging: Option<&ClientStaging>,
) -> io::Result<Option<IngestSample>> {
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
        if fill(input, buf, staging)? == 0 {
            return Ok(None);
        }
    }
}

fn fill(
    input: &mut impl Read,
    buf: &mut Vec<u8>,
    staging: Option<&ClientStaging>,
) -> io::Result<usize> {
    let mut tmp = [0; 64];
    let cap = staging.map_or(64, |staging| staging.reserve_upto(64));
    if cap == 0 {
        return Ok(0);
    }
    let n = input.read(&mut tmp[..cap])?;
    if let Some(staging) = staging {
        if n < cap {
            staging.release(cap - n);
        }
    }
    if n > 0 {
        buf.extend_from_slice(&tmp[..n]);
    }
    Ok(n)
}

fn fill_staged(
    input: &mut TcpStream,
    buf: &mut Vec<u8>,
    staging: &ClientStaging,
) -> io::Result<usize> {
    let mut tmp = [0; 64];
    loop {
        if staging.is_closed() {
            return Ok(0);
        }
        if let Some(cap) = staging.try_reserve_upto(64) {
            if cap == 0 {
                return Ok(0);
            }
            input.set_read_timeout(None)?;
            match input.read(&mut tmp[..cap]) {
                Ok(n) => {
                    if n < cap {
                        staging.release(cap - n);
                    }
                    if n > 0 {
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    return Ok(n);
                }
                Err(error) => {
                    staging.release(cap);
                    return Err(error);
                }
            }
        }
        input.set_read_timeout(Some(Duration::from_millis(25)))?;
        let mut probe = [0; 1];
        match input.peek(&mut probe) {
            Ok(0) => return Ok(0),
            Ok(_) => staging.wait_timeout(Duration::from_millis(25)),
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::TimedOut =>
            {
                staging.wait_timeout(Duration::from_millis(25));
            }
            Err(error) => return Err(error),
        }
    }
}
