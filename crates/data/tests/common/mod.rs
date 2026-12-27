use anyhow::Result;
use parquet::{
    data_type::{ByteArray, ByteArrayType, Int32Type},
    file::{properties::WriterProperties, writer::SerializedFileWriter},
    schema::parser::parse_message_type,
};
use std::path::Path;

/// Two independently encoded groups. Each contains a null list, an empty
/// list, a null element, and several repeated dictionary values.
pub fn parquet() -> Result<Vec<u8>> {
    let schema = parse_message_type(
        "message orders {
            REQUIRED INT32 id;
            OPTIONAL GROUP tags (LIST) {
                REPEATED GROUP list { OPTIONAL BINARY element (UTF8); }
            }
        }",
    )?;
    let props = WriterProperties::builder()
        .set_dictionary_enabled(true)
        .set_data_page_row_count_limit(2)
        .set_write_batch_size(2)
        .build();
    let mut writer = SerializedFileWriter::new(Vec::new(), schema.into(), props.into())?;
    for start in [0, 5] {
        let mut group = writer.next_row_group()?;
        let mut id = group.next_column()?.unwrap();
        id.typed::<Int32Type>()
            .write_batch(&(start..start + 5).collect::<Vec<_>>(), None, None)?;
        id.close()?;
        let mut tags = group.next_column()?.unwrap();
        tags.typed::<ByteArrayType>().write_batch(
            &["雪", "red", "red", "red"].map(ByteArray::from),
            Some(&[0, 1, 2, 3, 3, 3, 3]),
            Some(&[0, 0, 0, 0, 1, 1, 0]),
        )?;
        tags.close()?;
        let group = group.close()?;
        assert!(group.column(1).dictionary_page_offset().is_some());
    }
    Ok(writer.into_inner()?)
}

pub fn rejected_sql(dir: &Path, id: usize) -> [String; 9] {
    let file = dir
        .join("attached.db")
        .display()
        .to_string()
        .replace('\'', "''");
    [
        format!("INSERT INTO data VALUES ({id}, 'new')"),
        format!("UPDATE data SET name = 'new' WHERE id = {id} RETURNING id"),
        format!("DELETE FROM data WHERE id = {id} RETURNING id"),
        "DROP TABLE data".into(),
        format!("ATTACH '{file}' AS other"),
        "DETACH other".into(),
        format!("PRAGMA user_version = {id}"),
        "PRAGMA data_version".into(),
        format!("SELECT * FROM data; DELETE FROM data WHERE id = {id}"),
    ]
}
