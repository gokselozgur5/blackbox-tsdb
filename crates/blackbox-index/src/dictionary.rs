use blackbox_wal::ChannelKey;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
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
}

#[derive(Debug, Default)]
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
