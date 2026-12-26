//! CSV import into validated engine writes.

use blackbox_engine::engine::Engine;
use blackbox_wal::{AppendIo, Sample, SeriesId, WalAppender};
use std::{collections::HashMap, io::Read};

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

pub(crate) fn parse_records(input: &str) -> (Vec<Vec<String>>, Option<CsvInError>) {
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
            (false, '"') => return (records, Some(CsvInError::Malformed { row })),
            (false, other) => field.push(other),
        }
    }
    if quoted {
        return (records, Some(CsvInError::Malformed { row }));
    }
    if !field.is_empty() || !fields.is_empty() {
        fields.push(field);
        records.push(fields);
    }
    (records, None)
}

/// Decimal floats, plus `NaN:<16 hex digits>` for an exact NaN bit pattern.
fn decode_value(text: &str) -> Option<f64> {
    let Some(hex) = text.strip_prefix("NaN:") else {
        return text.parse().ok();
    };
    if hex.len() != 16 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let value = f64::from_bits(u64::from_str_radix(hex, 16).ok()?);
    value.is_nan().then_some(value)
}

fn decode_row(
    schema: &CsvSchema,
    fields: &[String],
    row: usize,
) -> Result<(SeriesId, Sample), CsvInError> {
    let [channel, t_ns, value] = fields else {
        return Err(CsvInError::Malformed { row });
    };
    let series = schema
        .series(channel)
        .ok_or(CsvInError::UnknownChannel { row })?;
    let t_ns = t_ns
        .parse::<i64>()
        .map_err(|_| CsvInError::Malformed { row })?;
    let value = decode_value(value).ok_or(CsvInError::Malformed { row })?;
    Ok((series, Sample { t_ns, value }))
}

/// Stream CSV rows into engine writes using a known channel schema.
///
/// The header must be `channel,t_ns,value`. Records are numbered from 1.
/// A malformed field stops the import and leaves earlier accepted rows durable.
pub fn import_csv<R: Read, B: AppendIo + ?Sized>(
    mut input: R,
    schema: &CsvSchema,
    engine: &Engine,
    wal: &mut WalAppender<'_, B>,
) -> Result<usize, CsvInError> {
    let mut text = String::new();
    input
        .read_to_string(&mut text)
        .map_err(|_| CsvInError::Io)?;
    let (records, parse_error) = parse_records(&text);
    let mut records = records.into_iter();
    let header = records.next().ok_or(CsvInError::Header)?;
    if header.as_slice() != ["channel", "t_ns", "value"] {
        return Err(CsvInError::Header);
    }
    let mut accepted = 0usize;
    for (index, fields) in records.enumerate() {
        let row = index + 2;
        let (series, sample) = decode_row(schema, &fields, row)?;
        engine
            .append(wal, series, sample)
            .map_err(|_| CsvInError::Write { row })?;
        accepted += 1;
    }
    match parse_error {
        Some(error) => Err(error),
        None => Ok(accepted),
    }
}
