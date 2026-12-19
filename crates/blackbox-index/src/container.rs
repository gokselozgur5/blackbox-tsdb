#[derive(Debug)]
pub(crate) enum Container {
    Sparse(Vec<u16>),
    Dense(Box<[u64]>),
}
impl Default for Container {
    fn default() -> Self {
        Self::Sparse(Vec::new())
    }
}
impl Container {
    pub(crate) fn insert(&mut self, id: u16) -> bool {
        match self {
            Self::Sparse(ids) => match ids.binary_search(&id) {
                Ok(_) => false,
                Err(index) => {
                    ids.insert(index, id);
                    if ids.len() > 4096 {
                        let mut words = vec![0; 1024].into_boxed_slice();
                        for &member in ids.iter() {
                            set_bit(&mut words, member);
                        }
                        *self = Self::Dense(words);
                    }
                    true
                }
            },
            Self::Dense(words) => set_bit(words, id),
        }
    }
    pub(crate) fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        let (ids, words): (&[u16], &[u64]) = match self {
            Self::Sparse(ids) => (ids, &[]),
            Self::Dense(words) => (&[], words),
        };
        let dense = (0..words.len() * 64)
            .filter(move |&id| words[id / 64] & (1 << (id % 64)) != 0)
            .map(|id| id as u16);
        ids.iter().copied().chain(dense)
    }
}
fn set_bit(words: &mut [u64], id: u16) -> bool {
    let word = &mut words[usize::from(id) / 64];
    let updated = *word | (1 << (id % 64));
    std::mem::replace(word, updated) != updated
}
