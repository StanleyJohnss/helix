//! Matching orders for the window example and the hot-path benchmarks.
use anyhow::{Context, Result};
use parquet::{
    basic::Compression,
    data_type::{ByteArray, ByteArrayType, Int64Type},
    file::{properties::WriterProperties, writer::SerializedFileWriter},
    schema::parser::parse_message_type,
};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

const CITIES: [&str; 4] = ["Moscow", "Berlin", "Paris", "Tokyo"];

pub fn csv(path: &Path, count: usize, damaged: bool) -> Result<()> {
    let mut out = BufWriter::new(File::create_new(path)?);
    writeln!(out, "id,city,amount,comment")?;
    for id in 0..count {
        let city = CITIES[id % CITIES.len()];
        let quote = if damaged && id == count / 2 { "\"" } else { "" };
        writeln!(out, "{id},{city},{},{quote}Отчёт {id}", id % 1000)?;
    }
    out.flush()?;
    Ok(())
}

pub fn parquet(path: &Path, count: usize) -> Result<()> {
    let schema = parse_message_type(
        "message orders {
            REQUIRED INT64 id;
            REQUIRED BINARY city (UTF8);
            REQUIRED INT64 amount;
            REQUIRED BINARY comment (UTF8);
        }",
    )?;
    let props = WriterProperties::builder()
        .set_compression(Compression::SNAPPY)
        .build();
    let mut writer = SerializedFileWriter::new(File::create(path)?, schema.into(), props.into())?;
    let cities = CITIES.map(ByteArray::from);
    const GROUP: usize = 32_768;
    for start in (0..count).step_by(GROUP) {
        let range = start..(start + GROUP).min(count);
        let mut group = writer.next_row_group()?;
        for field in ["id", "city", "amount", "comment"] {
            let mut column = group.next_column()?.context("Missing benchmark column")?;
            if matches!(field, "id" | "amount") {
                let values: Vec<_> = range
                    .clone()
                    .map(|i| {
                        if field == "id" {
                            i as i64
                        } else {
                            (i % 1000) as i64
                        }
                    })
                    .collect();
                column
                    .typed::<Int64Type>()
                    .write_batch(&values, None, None)?;
            } else {
                let values: Vec<_> = range
                    .clone()
                    .map(|i| {
                        if field == "city" {
                            cities[i % cities.len()].clone()
                        } else {
                            ByteArray::from(format!("Отчёт {i}").into_bytes())
                        }
                    })
                    .collect();
                column
                    .typed::<ByteArrayType>()
                    .write_batch(&values, None, None)?;
            }
            column.close()?;
        }
        group.close()?;
    }
    writer.close()?;
    Ok(())
}
