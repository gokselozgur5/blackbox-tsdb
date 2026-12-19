use std::mem::size_of;

const BITMAP_WORDS: usize = (u16::MAX as usize + 1) / u64::BITS as usize;
// A bitmap uses the same payload space as this many sparse identifiers.
const SPARSE_LIMIT: usize = BITMAP_WORDS * size_of::<u64>() / size_of::<u16>();

#[derive(Debug)]
pub(crate) enum Container {
    Sparse(Vec<u16>),
    Dense { words: Box<[u64]>, len: usize },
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
                    if ids.len() > SPARSE_LIMIT {
                        let mut words = vec![0; BITMAP_WORDS].into_boxed_slice();
                        for &member in ids.iter() {
                            set_bit(&mut words, member);
                        }
                        *self = Self::Dense {
                            words,
                            len: ids.len(),
                        };
                    }
                    true
                }
            },
            Self::Dense { words, len } => {
                let inserted = set_bit(words, id);
                *len += usize::from(inserted);
                inserted
            }
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        let (ids, words): (&[u16], &[u64]) = match self {
            Self::Sparse(ids) => (ids, &[]),
            Self::Dense { words, .. } => (&[], words),
        };
        ids.iter().copied().chain(bitmap_members(words))
    }
}

fn set_bit(words: &mut [u64], id: u16) -> bool {
    let word = &mut words[usize::from(id) / 64];
    let updated = *word | (1 << (id % 64));
    std::mem::replace(word, updated) != updated
}

fn bitmap_members(words: &[u64]) -> impl Iterator<Item = u16> + '_ {
    words.iter().enumerate().flat_map(|(index, &word)| {
        let mut bits = word;
        std::iter::from_fn(move || {
            if bits == 0 {
                return None;
            }
            let offset = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            Some((index * 64 + offset) as u16)
        })
    })
}
