//! CSV export of ordered replay rows.

use blackbox_wal::{Sample, SeriesId};
use std::io::{self, Write};

/// A CSV export could not finish. The output may contain a partial CSV.
#[derive(Debug)]
pub enum CsvOutError<E> {
    Io(io::Error),
    Replay(E),
    UnknownSeries { series: SeriesId },
}

/// Write replay rows in input order using the `channel,t_ns,value` header.
///
/// The channel lookup must return unique names that map back to the original
/// series in the import schema. Timestamps use decimal nanoseconds. A NaN
/// other than [`f64::NAN`] is written as `NaN:` and its 16 hex digit bits.
/// The writer is flushed before success is returned.
pub fn export_csv<'a, W, E>(
    mut output: W,
    rows: impl IntoIterator<Item = Result<(SeriesId, Sample), E>>,
    mut channel_name: impl FnMut(SeriesId) -> Option<&'a str>,
) -> Result<usize, CsvOutError<E>>
where
    W: Write,
{
    output
        .write_all(b"channel,t_ns,value\n")
        .map_err(CsvOutError::Io)?;
    let mut count = 0;
    for row in rows {
        let (series, sample) = row.map_err(CsvOutError::Replay)?;
        let channel = channel_name(series).ok_or(CsvOutError::UnknownSeries { series })?;
        write_channel(&mut output, channel).map_err(CsvOutError::Io)?;
        write!(output, ",{},", sample.t_ns).map_err(CsvOutError::Io)?;
        write_value(&mut output, sample.value).map_err(CsvOutError::Io)?;
        count += 1;
    }
    output.flush().map_err(CsvOutError::Io)?;
    Ok(count)
}

fn write_value(output: &mut impl Write, value: f64) -> io::Result<()> {
    if value.is_nan() && value.to_bits() != f64::NAN.to_bits() {
        writeln!(output, "NaN:{:016x}", value.to_bits())
    } else {
        writeln!(output, "{value}")
    }
}

fn write_channel(output: &mut impl Write, channel: &str) -> io::Result<()> {
    if channel.contains([',', '"', '\r', '\n']) {
        write!(output, "\"{}\"", channel.replace('"', "\"\""))
    } else {
        output.write_all(channel.as_bytes())
    }
}
