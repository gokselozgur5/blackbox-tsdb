//! CSV import into validated engine writes.

use blackbox_wal::SeriesId;
use std::collections::HashMap;

/// Known channel names mapped to catalog series identifiers.
#[derive(Clone, Debug, Default)]
pub struct CsvSchema {
    channels: HashMap<String, SeriesId>,
}

impl CsvSchema {
    /// Creates an empty schema.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the series that receives samples for `name`.
    pub fn insert(&mut self, name: impl Into<String>, series: SeriesId) {
        self.channels.insert(name.into(), series);
    }

    /// Looks up a channel after CSV unquoting.
    pub fn series(&self, name: &str) -> Option<SeriesId> {
        self.channels.get(name).copied()
    }
}

/// A CSV import could not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CsvInError {
    Io,
    Header,
    Malformed { row: usize },
    UnknownChannel { row: usize },
    Write { row: usize },
}

fn parse_records(input: &str) -> Result<Vec<Vec<String>>, CsvInError> {
    let mut records = Vec::new();
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut chars = input.chars().peekable();
    let mut quoted = false;
    let mut row = 1usize;
    while let Some(ch) = chars.next() {
        match (quoted, ch) {
            (true, '"') if chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            (true, '"') => quoted = false,
            (true, other) => field.push(other),
            (false, '"') if field.is_empty() => quoted = true,
            (false, ',') => fields.push(std::mem::take(&mut field)),
            (false, '\n') => {
                fields.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut fields));
                row += 1;
            }
            (false, '\r') if chars.peek() == Some(&'\n') => {}
            (false, '"') => return Err(CsvInError::Malformed { row }),
            (false, other) => field.push(other),
        }
    }
    if quoted {
        return Err(CsvInError::Malformed { row });
    }
    if !field.is_empty() || !fields.is_empty() {
        fields.push(field);
        records.push(fields);
    }
    Ok(records)
}

fn decode_row(
    schema: &CsvSchema,
    fields: &[String],
    row: usize,
) -> Result<(SeriesId, blackbox_wal::Sample), CsvInError> {
    let [channel, t_ns, value] = fields else {
        return Err(CsvInError::Malformed { row });
    };
    let series = schema
        .series(channel)
        .ok_or(CsvInError::UnknownChannel { row })?;
    let t_ns = t_ns
        .parse::<i64>()
        .map_err(|_| CsvInError::Malformed { row })?;
    let value = value
        .parse::<f64>()
        .map_err(|_| CsvInError::Malformed { row })?;
    Ok((series, blackbox_wal::Sample { t_ns, value }))
}
