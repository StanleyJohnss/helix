//! Keep the footer, not the rows. Decode only the requested columns of each
//! intersecting row group and skip whole data pages when the file allows it.
mod strings;

use crate::Row;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use parquet::{
    basic::{ConvertedType, LogicalType, Repetition, TimeUnit, Type},
    column::reader::{ColumnReader, ColumnReaderImpl},
    data_type::{ByteArray, DataType, Decimal},
    file::{
        metadata::{
            PageIndexPolicy, ParquetMetaData, ParquetMetaDataOptions, ParquetMetaDataReader,
            ParquetStatisticsPolicy,
        },
        properties::ReaderProperties,
        reader::RowGroupReader,
        serialized_reader::SerializedRowGroupReader,
    },
    record::Field,
    schema::types::{ColumnDescPtr, ColumnDescriptor, Type as Schema},
};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio_util::sync::CancellationToken;

pub(crate) struct Parquet {
    pub(crate) columns: Vec<String>,
    pub(crate) types: Vec<String>,
    pub(crate) total: usize,
    path: PathBuf,
    metadata: ParquetMetaData,
    group_ends: Vec<usize>,
}

fn check(cancel: &CancellationToken) -> Result<()> {
    ensure!(!cancel.is_cancelled(), "Data query cancelled.");
    Ok(())
}

impl Parquet {
    pub(crate) fn open(path: &Path, cancel: &CancellationToken) -> Result<Self> {
        check(cancel)?;
        let file = File::open(path)?;
        let mut options = ParquetMetaDataOptions::new();
        options.set_column_stats_policy(ParquetStatisticsPolicy::SkipAll);
        options.set_size_stats_policy(ParquetStatisticsPolicy::SkipAll);
        options.set_encoding_stats_policy(ParquetStatisticsPolicy::SkipAll);
        let mut metadata = ParquetMetaDataReader::new()
            .with_metadata_options(Some(options))
            .parse_and_finish(&file)?;
        let mut total = 0usize;
        let mut group_ends = Vec::with_capacity(metadata.num_row_groups());
        let mut first = u64::MAX;
        let mut last = 0;
        let mut bytes = 0;
        let file_len = file.metadata()?.len();
        for (index, group) in metadata.row_groups().iter().enumerate() {
            check(cancel)?;
            total = total
                .checked_add(metadata.row_group_num_rows(index)?)
                .context("Invalid Parquet row count")?;
            group_ends.push(total);
            for column in group.columns() {
                ensure!(
                    column.file_path().is_none_or(str::is_empty),
                    "Open the Parquet data file instead of its external metadata."
                );
                let start = column
                    .dictionary_page_offset()
                    .unwrap_or(column.data_page_offset());
                ensure!(
                    start >= 0
                        && column.compressed_size() >= 0
                        && start as u64 + column.compressed_size() as u64 <= file_len,
                    "Invalid Parquet column range."
                );
                if let Some(range) = column.offset_index_range() {
                    first = first.min(range.start);
                    last = last.max(range.end);
                    bytes += range.end - range.start;
                }
            }
        }
        ensure!(
            total == usize::try_from(metadata.file_metadata().num_rows())?,
            "Inconsistent Parquet row counts."
        );
        // The reader coalesces every index into a single read. If the indexes
        // are interspersed with data, skip by page headers instead.
        if bytes > 0 && last - first == bytes {
            let mut reader = ParquetMetaDataReader::new_with_metadata(metadata)
                .with_offset_index_policy(PageIndexPolicy::Optional);
            reader.read_page_indexes(&file)?;
            metadata = reader.finish()?;
            // Page boundaries are used for unchecked subtractions by the
            // decoder. A damaged optional index can be ignored safely.
            if !valid_pages(&metadata, cancel)? {
                metadata = metadata.into_builder().set_page_index(None).build();
            }
        }
        check(cancel)?;
        let leaves = metadata.file_metadata().schema_descr().columns();
        Ok(Self {
            columns: leaves.iter().map(|d| d.path().string()).collect(),
            types: leaves
                .iter()
                .map(|d| {
                    if d.max_rep_level() > 0 {
                        "text"
                    } else {
                        column_type(d)
                    }
                    .to_owned()
                })
                .collect(),
            path: path.to_owned(),
            metadata,
            total,
            group_ends,
        })
    }

    pub(crate) fn weight(&self) -> usize {
        self.metadata.memory_size()
            + self.path.capacity()
            + self.group_ends.capacity() * size_of::<usize>()
            + (self.columns.capacity() + self.types.capacity()) * size_of::<String>()
            + self
                .columns
                .iter()
                .chain(&self.types)
                .map(String::capacity)
                .sum::<usize>()
    }

    pub(crate) fn page(
        &self,
        offset: usize,
        limit: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<Row>> {
        self.projected_page(
            offset,
            limit,
            &(0..self.columns.len()).collect::<Vec<_>>(),
            cancel,
        )
    }

    pub(crate) fn projected_page(
        &self,
        offset: usize,
        limit: usize,
        indices: &[usize],
        cancel: &CancellationToken,
    ) -> Result<Vec<Row>> {
        check(cancel)?;
        let end = offset.saturating_add(limit).min(self.total);
        let requests: Vec<_> = (offset..end).zip(0..).collect();
        self.read(&requests, indices, cancel)
    }

    pub(crate) fn take(&self, rows: &[usize], cancel: &CancellationToken) -> Result<Vec<Row>> {
        check(cancel)?;
        let mut requests: Vec<_> = rows.iter().copied().zip(0..).collect();
        requests.sort_unstable();
        self.read(
            &requests,
            &(0..self.columns.len()).collect::<Vec<_>>(),
            cancel,
        )
    }

    // Requests are (source row, output slot) pairs sorted in file order. This
    // means a sorted view decodes each page at most once, even far from row 0.
    fn read(
        &self,
        mut requests: &[(usize, usize)],
        indices: &[usize],
        cancel: &CancellationToken,
    ) -> Result<Vec<Row>> {
        check(cancel)?;
        ensure!(
            indices.iter().all(|&i| i < self.columns.len()),
            "Unknown Parquet column."
        );
        if requests.is_empty() {
            return Ok(Vec::new());
        }
        // Parquet's File reader seeks on cloned handles, which share offsets.
        // Concurrent requests therefore need independently opened files.
        let file = Arc::new(File::open(&self.path)?);
        let properties = Arc::new(ReaderProperties::builder().build());
        let mut rows: Vec<Row> = (0..requests.len())
            .map(|_| Row::with_capacity(indices.len()))
            .collect();
        while let Some(&(row, _)) = requests.first() {
            let index = self.group_ends.partition_point(|&end| end <= row);
            let end = *self.group_ends.get(index).context("Unknown Parquet row")?;
            let size = requests.partition_point(|&(id, _)| id < end);
            let group = SerializedRowGroupReader::new(
                file.clone(),
                self.metadata.row_group(index),
                self.metadata.page_index_for_row_group(index),
                properties.clone(),
            )?;
            let mut batch = Batch {
                schema: self.metadata.file_metadata().schema(),
                start: end - self.metadata.row_group_num_rows(index)?,
                end,
                requests: &requests[..size],
                rows: &mut rows,
                cancel,
            };
            for &i in indices {
                check(cancel)?;
                let descriptor = &self.metadata.file_metadata().schema_descr().columns()[i];
                let reader = if descriptor.physical_type() == Type::BYTE_ARRAY {
                    let pages = strings::StringPages {
                        inner: group.get_column_page_reader(i)?,
                        column: descriptor.clone(),
                    };
                    ColumnReader::ByteArrayColumnReader(ColumnReaderImpl::new(
                        descriptor.clone(),
                        Box::new(pages),
                    ))
                } else {
                    group.get_column_reader(i)?
                };
                batch.column(reader, descriptor)?;
            }
            requests = &requests[size..];
        }
        check(cancel)?;
        Ok(rows)
    }
}

fn valid_pages(metadata: &ParquetMetaData, cancel: &CancellationToken) -> Result<bool> {
    for (row_group, group) in metadata.row_groups().iter().enumerate() {
        check(cancel)?;
        let index = metadata.page_index_for_row_group(row_group);
        for (col, column) in group.columns().iter().enumerate() {
            let Some(pages) = index.page_locations(col) else {
                continue;
            };
            let (start, len) = column.byte_range();
            let mut next = start;
            let mut row = -1;
            for page in pages {
                if page.first_row_index <= row
                    || page.first_row_index >= group.num_rows()
                    || (row < 0 && page.first_row_index != 0)
                    || page.offset < 0
                    || (page.offset as u64) < next
                    || page.compressed_page_size <= 0
                    || page.offset as u64 + page.compressed_page_size as u64 > start + len
                {
                    return Ok(false);
                }
                row = page.first_row_index;
                next = page.offset as u64 + page.compressed_page_size as u64;
            }
        }
    }
    Ok(true)
}

struct Batch<'a> {
    schema: &'a Schema,
    start: usize,
    end: usize,
    requests: &'a [(usize, usize)],
    rows: &'a mut [Row],
    cancel: &'a CancellationToken,
}

impl Batch<'_> {
    fn column(&mut self, reader: ColumnReader, d: &ColumnDescPtr) -> Result<()> {
        use ColumnReader::*;
        match reader {
            BoolColumnReader(r) => self.decode(r, d, |v| Ok(v.to_string())),
            Int32ColumnReader(r) => self.decode(r, d, |v| integer(d, i64::from(v))),
            Int64ColumnReader(r) => self.decode(r, d, |v| integer(d, v)),
            Int96ColumnReader(r) => self.decode(r, d, |v| {
                // INT96 covers dates outside i64 nanoseconds since the epoch.
                let day_nanos = u64::from(v.data()[0]) | (u64::from(v.data()[1]) << 32);
                let nanos = (day_nanos % 1_000_000_000) as u32;
                let t = DateTime::from_timestamp(v.to_seconds(), nanos)
                    .context("Invalid Parquet timestamp")?;
                Ok(timestamp(t, false))
            }),
            FloatColumnReader(r) => self.decode(r, d, |v| Ok(v.to_string())),
            DoubleColumnReader(r) => self.decode(r, d, |v| Ok(v.to_string())),
            ByteArrayColumnReader(r) => self.decode(r, d, |v| binary(d, v)),
            FixedLenByteArrayColumnReader(r) => self.decode(r, d, |v| binary(d, v.into())),
        }
    }

    fn decode<T: DataType>(
        &mut self,
        mut reader: ColumnReaderImpl<T>,
        d: &ColumnDescriptor,
        format: impl Fn(T::T) -> Result<String>,
    ) -> Result<()> {
        let lists = ListLevels::new(self.schema, d)?;
        let mut cursor = self.start;
        let mut values = Vec::new();
        let mut definitions = Vec::new();
        let mut repetitions = Vec::new();
        let mut first = 0;
        while first < self.requests.len() {
            check(self.cancel)?;
            let (row, slot) = self.requests[first];
            if row < cursor {
                let value = self.rows[self.requests[first - 1].1]
                    .last()
                    .cloned()
                    .context("Missing repeated Parquet row")?;
                self.rows[slot].push(value);
                first += 1;
                continue;
            }
            while cursor < row {
                let skip = (row - cursor).min(1 << 20);
                ensure!(reader.skip_records(skip)? == skip, "Missing Parquet rows.");
                cursor += skip;
                check(self.cancel)?;
            }
            let mut end = first + 1;
            while end < self.requests.len() && self.requests[end].0 == row + end - first {
                end += 1;
            }
            let count = end - first;
            definitions.clear();
            repetitions.clear();
            // At the group boundary ask for one more row. Otherwise a
            // short footer can make an overlong data page look complete.
            let at_end = row + count == self.end;
            let (read, _, _) = reader.read_records(
                count + usize::from(at_end),
                Some(&mut definitions),
                Some(&mut repetitions),
                &mut values,
            )?;
            ensure!(read == count, "Inconsistent Parquet column length.");
            check(self.cancel)?;
            let mut cells = values.drain(..).map(&format);
            let mut level = 0;
            for &(_, slot) in &self.requests[first..end] {
                let cell = if d.max_rep_level() == 0 {
                    if d.max_def_level() == 0 || definitions.get(level) == Some(&d.max_def_level())
                    {
                        Some(cells.next().context("Missing Parquet value")??)
                    } else {
                        None
                    }
                } else {
                    let begin = level;
                    while repetitions.get(level + 1).is_some_and(|&n| n > 0) {
                        level += 1;
                    }
                    let levels = definitions
                        .get(begin..=level)
                        .context("Missing Parquet list")?;
                    let reps = repetitions
                        .get(begin..=level)
                        .context("Missing Parquet repetition levels")?;
                    let mut text = String::new();
                    lists.write(&mut text, 0, levels, reps, &mut cells)?;
                    (text != "null").then_some(text)
                };
                self.rows[slot].push(cell);
                level += 1;
            }
            ensure!(cells.next().is_none(), "Unexpected Parquet values.");
            cursor = row + count;
            first = end;
        }
        Ok(())
    }
}

// Struct fields appear under dotted paths. Within a repeated field, the
// definition level of each REPEATED node separates null, [] and [null].
struct ListLevels {
    thresholds: Vec<i16>,
    max: i16,
    kind: &'static str,
}

impl ListLevels {
    fn new(mut node: &Schema, d: &ColumnDescriptor) -> Result<Self> {
        let mut thresholds = Vec::new();
        if d.max_rep_level() > 0 {
            let mut level = 0;
            for name in d.path().parts() {
                ensure!(node.is_group(), "Invalid Parquet list path.");
                node = node
                    .get_fields()
                    .iter()
                    .find(|f| f.name() == name)
                    .context("Missing Parquet list field")?;
                match node.get_basic_info().repetition() {
                    Repetition::REQUIRED => {}
                    Repetition::OPTIONAL => level += 1,
                    Repetition::REPEATED => {
                        level += 1;
                        thresholds.push(level);
                    }
                }
            }
        }
        Ok(Self {
            thresholds,
            max: d.max_def_level(),
            kind: column_type(d),
        })
    }

    fn write(
        &self,
        out: &mut String,
        depth: usize,
        defs: &[i16],
        reps: &[i16],
        cells: &mut dyn Iterator<Item = Result<String>>,
    ) -> Result<()> {
        let Some(&threshold) = self.thresholds.get(depth) else {
            ensure!(defs.len() == 1, "Invalid Parquet list element.");
            if defs[0] == self.max {
                let cell = cells.next().context("Missing Parquet list value")??;
                match self.kind {
                    "integer" | "boolean" => out.push_str(&cell),
                    "number" if cell.parse::<f64>().is_ok_and(f64::is_finite) => {
                        out.push_str(&cell)
                    }
                    _ => out.push_str(&serde_json::to_string(&cell)?),
                }
            } else {
                out.push_str("null");
            }
            return Ok(());
        };
        if defs[0] < threshold {
            ensure!(defs.len() == 1, "Invalid empty Parquet list.");
            out.push_str(if defs[0] + 1 == threshold {
                "[]"
            } else {
                "null"
            });
            return Ok(());
        }
        out.push('[');
        let mut start = 0;
        for end in 1..=defs.len() {
            if end == defs.len() || reps[end] as usize == depth + 1 {
                if start != 0 {
                    out.push(',');
                }
                self.write(out, depth + 1, &defs[start..end], &reps[start..end], cells)?;
                start = end;
            }
        }
        out.push(']');
        Ok(())
    }
}

fn column_type(d: &ColumnDescriptor) -> &'static str {
    use ConvertedType::*;
    match d.logical_type_ref() {
        Some(LogicalType::Timestamp(_)) => return "datetime",
        Some(LogicalType::Time(_)) => return "text",
        Some(LogicalType::Float16) => return "number",
        _ => {}
    }
    match d.converted_type() {
        DECIMAL => "number",
        DATE => "date",
        TIMESTAMP_MICROS | TIMESTAMP_MILLIS => "datetime",
        UTF8 | ENUM | JSON | TIME_MICROS | TIME_MILLIS => "text",
        _ => match d.physical_type() {
            Type::BOOLEAN => "boolean",
            Type::INT32 | Type::INT64 => "integer",
            Type::INT96 => "datetime",
            Type::FLOAT | Type::DOUBLE => "number",
            Type::BYTE_ARRAY | Type::FIXED_LEN_BYTE_ARRAY => "binary",
        },
    }
}

fn timestamp(t: DateTime<Utc>, utc: bool) -> String {
    if utc {
        t.to_rfc3339_opts(SecondsFormat::AutoSi, true)
    } else {
        format!("{:?}", t.naive_utc())
    }
}

fn integer(d: &ColumnDescriptor, value: i64) -> Result<String> {
    use ConvertedType::*;
    let logical = d.logical_type_ref();
    if let Some(LogicalType::Timestamp(t) | LogicalType::Time(t)) = logical {
        let dt = match t.unit {
            TimeUnit::MILLIS => DateTime::from_timestamp_millis(value),
            TimeUnit::MICROS => DateTime::from_timestamp_micros(value),
            TimeUnit::NANOS => Some(DateTime::from_timestamp_nanos(value)),
        }
        .context("Invalid Parquet timestamp")?;
        if matches!(logical, Some(LogicalType::Time(_))) {
            return Ok(dt.time().to_string());
        }
        return Ok(timestamp(dt, t.is_adjusted_to_u_t_c));
    }
    Ok(match d.converted_type() {
        UINT_32 => (value as u32).to_string(),
        UINT_64 => (value as u64).to_string(),
        DATE => Field::Date(value as i32).to_string(),
        DECIMAL => decimal(Decimal::from_i64(value, d.type_precision(), d.type_scale())),
        TIME_MILLIS => Field::TimeMillis(value as i32).to_string(),
        TIME_MICROS => Field::TimeMicros(value).to_string(),
        TIMESTAMP_MILLIS => timestamp(
            DateTime::from_timestamp_millis(value).context("Invalid Parquet timestamp")?,
            true,
        ),
        TIMESTAMP_MICROS => timestamp(
            DateTime::from_timestamp_micros(value).context("Invalid Parquet timestamp")?,
            true,
        ),
        _ => value.to_string(),
    })
}

fn decimal(value: Decimal) -> String {
    let mut text = Field::Decimal(value).to_string();
    if text.ends_with('.') {
        text.pop();
    }
    text
}

fn binary(d: &ColumnDescPtr, value: ByteArray) -> Result<String> {
    use ConvertedType::*;
    Ok(match d.converted_type() {
        UTF8 | ENUM | JSON => std::str::from_utf8(value.data())?.to_owned(),
        DECIMAL => decimal(Decimal::from_bytes(
            value,
            d.type_precision(),
            d.type_scale(),
        )),
        _ if d.logical_type_ref() == Some(&LogicalType::Float16) => {
            Field::convert_byte_array(d, value)?.to_string()
        }
        _ => format!("BLOB ({} bytes)", value.len()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use parquet::{
        basic::Compression,
        data_type::{ByteArrayType, Int32Type, Int64Type},
        file::{
            properties::{EnabledStatistics, WriterProperties},
            writer::SerializedFileWriter,
        },
        schema::parser::parse_message_type,
    };

    #[test]
    fn windows_preserve_nulls_types_and_requested_order_across_groups() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Заказы.parquet");
        let schema = parse_message_type(
            "message orders {
                REQUIRED INT64 id (UINT_64);
                OPTIONAL BINARY city (UTF8);
                REQUIRED INT32 price (DECIMAL(9,2));
                REQUIRED INT64 at (TIMESTAMP(NANOS,true));
                OPTIONAL GROUP tags (LIST) {
                    REPEATED GROUP list { OPTIONAL BINARY element (UTF8); }
                }
            }",
        )?;
        for compression in [
            Compression::SNAPPY,
            Compression::ZSTD(Default::default()),
            Compression::GZIP(Default::default()),
        ] {
            let props = WriterProperties::builder()
                .set_compression(compression)
                .set_data_page_row_count_limit(2)
                .set_write_batch_size(2)
                .set_statistics_enabled(EnabledStatistics::None)
                .set_offset_index_disabled(compression == Compression::SNAPPY)
                .build();
            let mut writer = SerializedFileWriter::new(
                File::create(&path)?,
                schema.clone().into(),
                props.into(),
            )?;
            for start in [-1i64, 5] {
                let mut group = writer.next_row_group()?;
                let mut id = group.next_column()?.unwrap();
                id.typed::<Int64Type>().write_batch(
                    &(start..start + 6).collect::<Vec<_>>(),
                    None,
                    None,
                )?;
                id.close()?;
                let mut city = group.next_column()?.unwrap();
                city.typed::<ByteArrayType>().write_batch(
                    &["Москва", "Paris", "", "東京"].map(ByteArray::from),
                    Some(&[1, 0, 1, 1, 0, 1]),
                    None,
                )?;
                city.close()?;
                let mut price = group.next_column()?.unwrap();
                price
                    .typed::<Int32Type>()
                    .write_batch(&[-1, 2, 3, 4, 5, 600], None, None)?;
                price.close()?;
                let mut at = group.next_column()?.unwrap();
                at.typed::<Int64Type>()
                    .write_batch(&[-1, 0, 1, 2, 3, 4], None, None)?;
                at.close()?;
                let mut tags = group.next_column()?.unwrap();
                tags.typed::<ByteArrayType>().write_batch(
                    &["a", "б", "c", "d"].map(ByteArray::from),
                    Some(&[3, 3, 1, 0, 2, 3, 3]),
                    Some(&[0, 1, 0, 0, 0, 0, 0]),
                )?;
                tags.close()?;
                group.close()?;
            }
            writer.close()?;
            let cancel = CancellationToken::new();
            let file = Parquet::open(&path, &cancel)?;
            assert_eq!(
                file.columns,
                ["id", "city", "price", "at", "tags.list.element"]
            );
            assert_eq!(
                file.types,
                ["integer", "text", "number", "datetime", "text"]
            );
            assert!(file.weight() > 0);
            let all = file.page(0, 15, &cancel)?;
            assert_eq!(all.len(), 12);
            assert_eq!(
                all[0],
                [
                    "18446744073709551615",
                    "Москва",
                    "-0.01",
                    "1969-12-31T23:59:59.999999999Z",
                    r#"["a","б"]"#
                ]
                .map(|s| Some(s.to_owned()))
            );
            assert_eq!(all[1][1], None);
            assert_eq!(all[3][1].as_deref(), Some(""));
            assert_eq!(all[1][4].as_deref(), Some("[]"));
            assert_eq!(all[2][4], None);
            assert_eq!(all[3][4].as_deref(), Some("[null]"));
            assert_eq!(file.page(4, 4, &cancel)?, all[4..8]);
            let ids = [9, 8, 3, 5, 2, 0, 3, 10];
            assert_eq!(file.take(&ids, &cancel)?, ids.map(|i| all[i].clone()));
            let selection = file.projected_page(5, 3, &[2, 1], &cancel)?;
            assert_eq!(
                selection[0],
                [Some("6.00".to_owned()), Some("東京".to_owned())]
            );
            assert_eq!(selection[2], [Some("0.02".to_owned()), None]);
            cancel.cancel();
            assert!(file.page(0, 1, &cancel).is_err());
        }
        Ok(())
    }

    #[test]
    fn nested_lists_keep_empty_and_null_children_in_their_own_record() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let schema = parse_message_type(
            "message data {
                OPTIONAL GROUP nested (LIST) {
                    REPEATED GROUP list {
                        OPTIONAL GROUP element (LIST) {
                            REPEATED GROUP list { OPTIONAL INT32 element; }
                        }
                    }
                }
            }",
        )?;
        let mut writer =
            SerializedFileWriter::new(file.reopen()?, schema.into(), Default::default())?;
        let mut group = writer.next_row_group()?;
        let mut nested = group.next_column()?.unwrap();
        nested.typed::<Int32Type>().write_batch(
            &[1, 2, 3],
            Some(&[5, 4, 3, 2, 5, 3, 0, 1, 5]),
            Some(&[0, 2, 1, 1, 1, 0, 0, 0, 0]),
        )?;
        nested.close()?;
        group.close()?;
        writer.close()?;
        let cancel = CancellationToken::new();
        let source = Parquet::open(file.path(), &cancel)?;
        let result = source.page(0, 5, &cancel)?;
        assert_eq!(
            result
                .iter()
                .map(|row| row[0].as_deref())
                .collect::<Vec<_>>(),
            [
                Some("[[1,null],[],null,[2]]"),
                Some("[[]]"),
                None,
                Some("[]"),
                Some("[[3]]")
            ],
        );
        Ok(())
    }

    #[test]
    fn incomplete_string_length_returns_an_error() -> Result<()> {
        let schema = parse_message_type("message data { REQUIRED BINARY label (UTF8); }")?;
        let props = WriterProperties::builder()
            .set_dictionary_enabled(false)
            .set_statistics_enabled(EnabledStatistics::None)
            .build();
        let mut writer = SerializedFileWriter::new(Vec::new(), schema.into(), props.into())?;
        let mut group = writer.next_row_group()?;
        let mut column = group.next_column()?.unwrap();
        column.typed::<ByteArrayType>().write_batch(
            &["Paris", ""].map(ByteArray::from),
            None,
            None,
        )?;
        column.close()?;
        group.close()?;
        let mut bytes = writer.into_inner()?;
        // A damaged first length leaves an incomplete prefix for the next row.
        let label = bytes.windows(5).position(|w| w == b"Paris").unwrap();
        bytes[label - 4] += 1;
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(file.path(), bytes)?;
        let cancel = CancellationToken::new();
        let table = Parquet::open(file.path(), &cancel)?;
        assert!(table.page(0, 2, &cancel).is_err());
        Ok(())
    }

    #[test]
    fn reject_a_short_footer_that_would_hide_rows() -> Result<()> {
        use parquet::file::metadata::ParquetMetaDataWriter;

        let file = tempfile::NamedTempFile::new()?;
        let schema = parse_message_type("message data { REQUIRED INT32 id; }")?;
        let mut writer =
            SerializedFileWriter::new(file.reopen()?, schema.into(), Default::default())?;
        let mut group = writer.next_row_group()?;
        let mut column = group.next_column()?.unwrap();
        column
            .typed::<Int32Type>()
            .write_batch(&[1, 2], None, None)?;
        column.close()?;
        group.close()?;
        let metadata = writer.close()?;
        let short = metadata
            .row_group(0)
            .clone()
            .into_builder()
            .set_num_rows(1)
            .build()?;
        let broken = metadata
            .into_builder()
            .set_row_groups(vec![short])
            .set_page_index(None)
            .build();
        let sink = File::options().append(true).open(file.path())?;
        ParquetMetaDataWriter::new(sink, &broken)
            .with_preserve_page_index_locations(false)
            .finish()?;

        let cancel = CancellationToken::new();
        let source = Parquet::open(file.path(), &cancel)?;
        assert!(source.page(0, 2, &cancel).is_err());
        Ok(())
    }
}
