/// A channel name and its tags in key order.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ChannelKey {
    name: String,
    tags: Vec<(String, String)>,
}

/// An invalid set of channel tags.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChannelKeyError {
    DuplicateTagKey,
}

impl ChannelKey {
    /// Preserves exact UTF-8. Names, keys, and values may be empty.
    /// Returns an error for repeated keys, even when their values agree.
    pub fn new(name: &str, tags: &[(&str, &str)]) -> Result<Self, ChannelKeyError> {
        let name = name.to_owned();
        let mut tags: Vec<_> = tags
            .iter()
            .map(|&(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        tags.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        if tags.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(ChannelKeyError::DuplicateTagKey);
        }
        Ok(Self { name, tags })
    }

    /// Returns the original channel name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the original tag strings in ascending key order.
    pub fn tags(&self) -> &[(String, String)] {
        &self.tags
    }
}
