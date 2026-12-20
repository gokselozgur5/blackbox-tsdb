use blackbox_wal::ChannelKey;
use std::collections::{HashMap, HashSet};

/// A zero-based identifier scoped to a single dictionary and its saved images.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StringId(pub u32);

/// Identifiers for the two fields of a tag.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TagRef {
    pub key: StringId,
    pub value: StringId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DictionaryError {
    TooManyStrings,
    UnknownString(StringId),
    TruncatedReference,
    OversizeReference,
    DuplicateTagKey(StringId),
}

/// An append-only mapping from exact UTF-8 strings to stable identifiers.
#[derive(Clone, Debug, Default)]
pub struct TagDictionary {
    pub(crate) strings: Vec<String>,
    ids: HashMap<String, StringId>,
}

impl TagDictionary {
    pub fn intern(&mut self, text: &str) -> Result<StringId, DictionaryError> {
        if let Some(&id) = self.ids.get(text) {
            return Ok(id);
        }
        let id = StringId(
            u32::try_from(self.strings.len()).map_err(|_| DictionaryError::TooManyStrings)?,
        );
        self.strings.push(text.to_owned());
        self.ids.insert(text.to_owned(), id);
        Ok(id)
    }

    /// Interns the exact tag strings in the catalog's canonical key order.
    pub fn intern_tags(&mut self, channel: &ChannelKey) -> Result<Vec<TagRef>, DictionaryError> {
        channel
            .tags()
            .iter()
            .map(|(key, value)| {
                Ok(TagRef {
                    key: self.intern(key)?,
                    value: self.intern(value)?,
                })
            })
            .collect()
    }

    pub fn resolve(&self, id: StringId) -> Option<&str> {
        self.strings.get(id.0 as usize).map(String::as_str)
    }

    /// Resolves both fields and reports the first unknown identifier.
    pub fn resolve_tag(&self, tag: TagRef) -> Result<(&str, &str), DictionaryError> {
        let resolve = |id| self.resolve(id).ok_or(DictionaryError::UnknownString(id));
        Ok((resolve(tag.key)?, resolve(tag.value)?))
    }
}

impl TagRef {
    /// Encodes the key and value as two little-endian identifiers.
    pub fn to_le_bytes(self) -> [u8; 8] {
        let mut bytes = [0; 8];
        bytes[..4].copy_from_slice(&self.key.0.to_le_bytes());
        bytes[4..].copy_from_slice(&self.value.0.to_le_bytes());
        bytes
    }
}

impl TagDictionary {
    /// Decodes one reference and checks both identifiers against this dictionary.
    pub fn decode_tag(&self, bytes: &[u8]) -> Result<TagRef, DictionaryError> {
        let (key, tail) = bytes
            .split_first_chunk()
            .ok_or(DictionaryError::TruncatedReference)?;
        let (value, rest) = tail
            .split_first_chunk()
            .ok_or(DictionaryError::TruncatedReference)?;
        if !rest.is_empty() {
            return Err(DictionaryError::OversizeReference);
        }
        let tag = TagRef {
            key: StringId(u32::from_le_bytes(*key)),
            value: StringId(u32::from_le_bytes(*value)),
        };
        self.resolve_tag(tag)?;
        Ok(tag)
    }

    /// Resolves a set of references in input order and rejects repeated keys.
    pub fn resolve_tags(&self, tags: &[TagRef]) -> Result<Vec<(&str, &str)>, DictionaryError> {
        let mut keys = HashSet::new();
        tags.iter()
            .map(|&tag| {
                let pair = self.resolve_tag(tag)?;
                if !keys.insert(tag.key) {
                    return Err(DictionaryError::DuplicateTagKey(tag.key));
                }
                Ok(pair)
            })
            .collect()
    }
}

impl std::fmt::Display for DictionaryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyStrings => formatter.write_str("dictionary exhausted its identifiers"),
            Self::UnknownString(id) => write!(formatter, "unknown string identifier {}", id.0),
            Self::TruncatedReference => formatter.write_str("truncated tag reference"),
            Self::OversizeReference => formatter.write_str("oversize tag reference"),
            Self::DuplicateTagKey(id) => write!(formatter, "duplicate tag key identifier {}", id.0),
        }
    }
}

impl std::error::Error for DictionaryError {}
