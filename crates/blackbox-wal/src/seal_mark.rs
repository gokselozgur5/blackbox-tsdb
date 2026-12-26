/// What a seal mark records about a segment publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    Begin = 1,
    Committed = 2,
    Aborted = 3,
}
