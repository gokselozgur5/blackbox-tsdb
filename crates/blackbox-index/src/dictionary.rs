use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct StringId(pub u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DictionaryError {
    TooManyStrings,
}

#[derive(Debug, Default)]
pub struct TagDictionary {
    strings: Vec<String>,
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
}
