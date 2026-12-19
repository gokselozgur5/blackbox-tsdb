use crate::{CatalogError, ChannelKey, SeriesId, StorageError, WalFrame};

// The file begins with BCAT and a little-endian u16 version. Version one
// uses WAL frames with a zero timestamp and a channel key payload.
pub(crate) const HEADER: &[u8; 6] = b"BCAT\x01\x00";

// The payload is a name, a u16 tag count, then key and value pairs.
// Each UTF-8 string starts with its byte length as a little-endian u16.
pub(crate) fn encode(id: SeriesId, key: &ChannelKey, offset: u64) -> Result<Vec<u8>, CatalogError> {
    let bounds = |len| CatalogError::Frame(StorageError::BoundsViolation { offset, len });
    let mut payload = Vec::new();
    push_string(&mut payload, key.name(), offset)?;
    let count = u16::try_from(key.tags().len()).map_err(|_| bounds(key.tags().len()))?;
    payload.extend_from_slice(&count.to_le_bytes());
    for (name, value) in key.tags() {
        push_string(&mut payload, name, offset)?;
        push_string(&mut payload, value, offset)?;
    }
    WalFrame {
        series: id,
        t_ns: 0,
        payload: &payload,
    }
    .encode(offset)
    .map_err(CatalogError::Frame)
}

fn push_string(payload: &mut Vec<u8>, value: &str, offset: u64) -> Result<(), CatalogError> {
    let remaining = usize::from(u16::MAX).saturating_sub(payload.len() + 2);
    if value.len() > remaining {
        return Err(CatalogError::Frame(StorageError::BoundsViolation {
            offset,
            len: value.len(),
        }));
    }
    payload.extend_from_slice(&(value.len() as u16).to_le_bytes());
    payload.extend_from_slice(value.as_bytes());
    Ok(())
}

pub(crate) fn decode(
    bytes: &[u8],
    offset: u64,
) -> Result<(SeriesId, ChannelKey, usize), CatalogError> {
    let (frame, consumed) = WalFrame::decode(bytes, offset).map_err(CatalogError::Frame)?;
    if frame.t_ns != 0 {
        return Err(CatalogError::InvalidKey { offset });
    }
    let key = decode_key(frame.payload).ok_or(CatalogError::InvalidKey { offset })?;
    Ok((frame.series, key, consumed))
}

fn decode_key(mut bytes: &[u8]) -> Option<ChannelKey> {
    let name = read_string(&mut bytes)?;
    let count = usize::from(read_u16(&mut bytes)?);
    if count > bytes.len() / 4 {
        return None;
    }
    let mut tags = Vec::with_capacity(count);
    for _ in 0..count {
        tags.push((read_string(&mut bytes)?, read_string(&mut bytes)?));
    }
    if !bytes.is_empty() {
        return None;
    }
    ChannelKey::new(name, &tags).ok()
}

fn read_u16(bytes: &mut &[u8]) -> Option<u16> {
    let value = u16::from_le_bytes(*bytes.first_chunk()?);
    *bytes = &bytes[2..];
    Some(value)
}

fn read_string<'a>(bytes: &mut &'a [u8]) -> Option<&'a str> {
    let len = usize::from(read_u16(bytes)?);
    let (value, rest) = bytes.split_at_checked(len)?;
    *bytes = rest;
    std::str::from_utf8(value).ok()
}

pub(crate) fn replay(bytes: &[u8]) -> Result<crate::SeriesRegistry, CatalogError> {
    use std::collections::{BTreeMap, BTreeSet};

    let header = bytes
        .first_chunk::<6>()
        .filter(|header| header[..4] == HEADER[..4])
        .ok_or(CatalogError::InvalidHeader)?;
    let version = u16::from_le_bytes([header[4], header[5]]);
    if version != 1 {
        return Err(CatalogError::UnsupportedVersion(version));
    }

    let mut entries = BTreeMap::new();
    let mut identifiers = BTreeSet::new();
    let mut offset = HEADER.len();
    while offset < bytes.len() {
        let (id, key, consumed) = decode(&bytes[offset..], offset as u64)?;
        if let Some(existing) = entries.get(&key) {
            if *existing != id {
                return Err(CatalogError::Conflict {
                    offset: offset as u64,
                    id,
                });
            }
        } else if identifiers.insert(id) {
            entries.insert(key, id);
        } else {
            return Err(CatalogError::Conflict {
                offset: offset as u64,
                id,
            });
        }
        offset += consumed;
    }
    Ok(crate::SeriesRegistry::from_entries(entries))
}
