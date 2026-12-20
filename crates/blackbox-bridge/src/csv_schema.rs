//! Explicit mapping from CSV source columns to catalog channels.

/// One source column bound to a catalog channel and declared unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MappedChannel {
    pub column: String,
    pub name: String,
    pub unit: String,
}

/// Explicit mapping from source CSV columns to channels.
#[derive(Clone, Debug)]
pub struct ColumnMap {
    time_column: String,
    channels: Vec<MappedChannel>,
}

impl ColumnMap {
    /// Starts a mapping whose timestamp source is `time_column`.
    pub fn new(time_column: impl Into<String>) -> Self {
        Self {
            time_column: time_column.into(),
            channels: Vec::new(),
        }
    }

    /// Binds `column` to channel `name` with the declared `unit`.
    pub fn map_channel(
        &mut self,
        column: impl Into<String>,
        name: impl Into<String>,
        unit: impl Into<String>,
    ) {
        self.channels.push(MappedChannel {
            column: column.into(),
            name: name.into(),
            unit: unit.into(),
        });
    }
}

/// A mapped CSV import could not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CsvSchemaError {
    Io,
    Header,
    MissingColumn { column: String },
    AmbiguousColumn { column: String },
    Malformed { row: usize },
    Catalog,
    Write { row: usize },
}

fn find_column(header: &[String], name: &str) -> Result<usize, CsvSchemaError> {
    let mut found = None;
    for (index, column) in header.iter().enumerate() {
        if column == name {
            if found.is_some() {
                return Err(CsvSchemaError::AmbiguousColumn {
                    column: name.to_owned(),
                });
            }
            found = Some(index);
        }
    }
    found.ok_or_else(|| CsvSchemaError::MissingColumn {
        column: name.to_owned(),
    })
}
