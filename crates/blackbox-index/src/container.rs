use std::mem::size_of;

const BITMAP_WORDS: usize = (u16::MAX as usize + 1) / u64::BITS as usize;
// A bitmap uses the same payload space as this many sparse identifiers.
const SPARSE_LIMIT: usize = BITMAP_WORDS * size_of::<u64>() / size_of::<u16>();

#[derive(Clone, Debug)]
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

    pub(crate) fn remove(&mut self, id: u16) -> bool {
        match self {
            Self::Sparse(ids) => {
                let Ok(index) = ids.binary_search(&id) else {
                    return false;
                };
                ids.remove(index);
            }
            Self::Dense { words, len } => {
                let word = &mut words[usize::from(id) / 64];
                let mask = 1 << (id % 64);
                if *word & mask == 0 {
                    return false;
                }
                *word &= !mask;
                *len -= 1;
                // Leave space between the thresholds to avoid repeated conversions.
                if *len <= SPARSE_LIMIT / 2 {
                    *self = Self::Sparse(bitmap_members(words).collect());
                }
            }
        }
        true
    }

    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Self::Sparse(ids) if ids.is_empty())
    }

    pub(crate) fn contains(&self, id: u16) -> bool {
        match self {
            Self::Sparse(ids) => ids.binary_search(&id).is_ok(),
            Self::Dense { words, .. } => words[usize::from(id) / 64] & (1 << (id % 64)) != 0,
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        self.iter_from(0)
    }

    pub(crate) fn iter_from(&self, start: u16) -> impl Iterator<Item = u16> + '_ {
        let sparse_start = match self {
            Self::Sparse(ids) => ids.partition_point(|&id| id < start),
            Self::Dense { .. } => 0,
        };
        let (ids, words, dense_start): (&[u16], &[u64], u16) = match self {
            Self::Sparse(ids) => (&ids[sparse_start..], &[], 0),
            Self::Dense { words, .. } => (&[], words, start),
        };
        ids.iter()
            .copied()
            .chain(bitmap_members_from(words, dense_start))
    }
}

fn set_bit(words: &mut [u64], id: u16) -> bool {
    let word = &mut words[usize::from(id) / 64];
    let updated = *word | (1 << (id % 64));
    std::mem::replace(word, updated) != updated
}

fn bitmap_members(words: &[u64]) -> impl Iterator<Item = u16> + '_ {
    bitmap_members_from(words, 0)
}

fn bitmap_members_from(words: &[u64], start: u16) -> impl Iterator<Item = u16> + '_ {
    let start_word = usize::from(start) / 64;
    let start_bit = u32::from(start % 64);
    words
        .iter()
        .enumerate()
        .skip(start_word)
        .flat_map(move |(index, &word)| {
            let mut bits = if index == start_word {
                word & (!0u64 << start_bit)
            } else {
                word
            };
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
