//! Explicit mapping from CSV source columns to catalog channels.

use crate::csvin::{parse_records, CsvInError};
use blackbox_engine::engine::Engine;
use blackbox_wal::{AppendIo, ChannelKey, Sample, SeriesCatalog, WalAppender};
use std::collections::HashSet;
use std::io::Read;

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

struct Resolved {
    time: usize,
    channels: Vec<(usize, ChannelKey)>,
}

fn resolve(header: &[String], mapping: &ColumnMap) -> Result<Resolved, CsvSchemaError> {
    let mut seen = HashSet::new();
    for column in header {
        if !seen.insert(column.as_str()) {
            return Err(CsvSchemaError::AmbiguousColumn {
                column: column.clone(),
            });
        }
    }
    let time = find_column(header, &mapping.time_column)?;
    let mut used = HashSet::new();
    used.insert(mapping.time_column.as_str());
    let mut channels = Vec::new();
    for mapped in &mapping.channels {
        if !used.insert(mapped.column.as_str()) {
            return Err(CsvSchemaError::AmbiguousColumn {
                column: mapped.column.clone(),
            });
        }
        let index = find_column(header, &mapped.column)?;
        let key = ChannelKey::new(&mapped.name, &[("unit", mapped.unit.as_str())])
            .map_err(|_| CsvSchemaError::Catalog)?;
        channels.push((index, key));
    }
    Ok(Resolved { time, channels })
}

fn decode_row(
    resolved: &Resolved,
    fields: &[String],
    width: usize,
    row: usize,
) -> Result<(i64, Vec<f64>), CsvSchemaError> {
    if fields.len() != width {
        return Err(CsvSchemaError::Malformed { row });
    }
    let t_ns = fields[resolved.time]
        .parse::<i64>()
        .map_err(|_| CsvSchemaError::Malformed { row })?;
    let mut values = Vec::with_capacity(resolved.channels.len());
    for (index, _) in &resolved.channels {
        let value = fields[*index]
            .parse::<f64>()
            .map_err(|_| CsvSchemaError::Malformed { row })?;
        values.push(value);
    }
    Ok((t_ns, values))
}

type DecodedRow = (i64, Vec<f64>);

fn load_mapped<R: Read>(
    mut input: R,
    mapping: &ColumnMap,
) -> Result<(Resolved, Vec<DecodedRow>), CsvSchemaError> {
    let mut text = String::new();
    input
        .read_to_string(&mut text)
        .map_err(|_| CsvSchemaError::Io)?;
    let (records, parse_error) = parse_records(&text);
    let mut records = records.into_iter();
    let header = records.next().ok_or(CsvSchemaError::Header)?;
    let resolved = resolve(&header, mapping)?;
    if let Some(CsvInError::Malformed { row }) = parse_error {
        return Err(CsvSchemaError::Malformed { row });
    }
    let width = header.len();
    let mut decoded = Vec::new();
    for (index, fields) in records.enumerate() {
        let row = index + 2;
        decoded.push(decode_row(&resolved, &fields, width, row)?);
    }
    Ok((resolved, decoded))
}

/// Import a wide CSV through an explicit column mapping.
///
/// Header columns may appear in any order. Mapping and header checks run
/// before any catalog registration. Timestamps stay integer nanoseconds.
pub fn import_mapped_csv<R, C, B>(
    input: R,
    mapping: &ColumnMap,
    catalog: &mut SeriesCatalog<'_, C>,
    engine: &Engine,
    wal: &mut WalAppender<'_, B>,
) -> Result<usize, CsvSchemaError>
where
    R: Read,
    C: AppendIo + ?Sized,
    B: AppendIo + ?Sized,
{
    let (resolved, decoded) = load_mapped(input, mapping)?;
    let mut ids = Vec::new();
    for (_, key) in &resolved.channels {
        ids.push(
            catalog
                .register(key.clone())
                .map_err(|_| CsvSchemaError::Catalog)?,
        );
    }
    let mut accepted = 0usize;
    for (t_ns, values) in decoded {
        let row = accepted + 2;
        for (series, value) in ids.iter().copied().zip(values) {
            engine
                .append(wal, series, Sample { t_ns, value })
                .map_err(|_| CsvSchemaError::Write { row })?;
        }
        accepted += 1;
    }
    Ok(accepted)
}
