#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeriesId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub t_ns: i64,
    pub value: f64,
}
