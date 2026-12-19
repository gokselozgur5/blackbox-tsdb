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
