mod pages;

use super::{Control, Format, MAX_BYTES, MAX_FIELDS, Push};
use anyhow::{Context, Result, ensure};
use parquet::{basic::Compression, file::reader::FileReader, record::Field};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

fn open(mut file: File, control: &Control) -> Result<pages::Reader> {
    control.stage("Reading Parquet metadata");
    let length = file.metadata()?.len();
    ensure!(length >= 12, "Incomplete Parquet file.");
    file.seek(SeekFrom::End(-8))?;
    let mut footer = [0u8; 8];
    file.read_exact(&mut footer)?;
    ensure!(
        &footer[4..] == b"PAR1",
        "Expected an unencrypted Parquet footer."
    );
    let size = u32::from_le_bytes(footer[..4].try_into()?) as u64;
    ensure!(size <= length - 12, "Invalid Parquet footer size.");
    ensure!(size <= 64 * 1024 * 1024, "Parquet metadata exceeds 64 MiB.");
    let reader = pages::Reader::new(file, control.cancel.clone())?;
    let meta = reader.metadata().file_metadata();
    let schema = meta.schema_descr();
    ensure!(meta.num_rows() >= 0, "Invalid Parquet row count.");
    ensure!(
        (1..=MAX_FIELDS).contains(&schema.num_columns()),
        "Parquet tables must have 1–{MAX_FIELDS} fields."
    );
    ensure!(
        schema
            .root_schema()
            .get_fields()
            .iter()
            .all(|f| f.is_primitive())
            && schema.columns().iter().all(|c| c.max_rep_level() == 0),
        "Nested or repeated Parquet fields aren't supported. Flatten the table first."
    );
    for group in reader.metadata().row_groups() {
        control.check()?;
        ensure!(group.num_rows() >= 0, "Invalid Parquet row group size.");
        for column in group.columns() {
            ensure!(
                column.file_path().is_none(),
                "Parquet columns in other files aren't supported."
            );
            ensure!(
                column.compression() != Compression::LZO,
                "LZO-compressed Parquet is not supported. Use Snappy or Zstandard instead."
            );
        }
    }
    Ok(reader)
}

pub(super) fn inspect(file: File, control: &Control) -> Result<Format> {
    let reader = open(file, control)?;
    let meta = reader.metadata().file_metadata();
    Ok(Format::Parquet {
        fields: meta
            .schema_descr()
            .columns()
            .iter()
            .map(|c| c.name().to_string())
            .collect(),
        rows: meta.num_rows() as u64,
    })
}

fn display(field: Field) -> Result<String> {
    Ok(match field {
        Field::Null => String::new(),
        Field::Str(value) => value,
        Field::Bytes(bytes) => {
            ensure!(
                bytes.len() < MAX_BYTES / 2,
                "Binary field exceeds 8 MiB as text."
            );
            let mut hex = String::with_capacity(bytes.len() * 2 + 2);
            hex.push_str("0x");
            const DIGITS: &[u8; 16] = b"0123456789abcdef";
            for b in bytes.data() {
                hex.push(DIGITS[(b >> 4) as usize] as char);
                hex.push(DIGITS[(b & 15) as usize] as char);
            }
            hex
        }
        Field::Float(x) => x.to_string(),
        Field::Double(x) => x.to_string(),
        other => other.to_string(),
    })
}

pub(super) fn read(file: File, control: &Control, push: &mut Push<'_>) -> Result<()> {
    let reader = open(file, control)?;
    let meta = reader.metadata().file_metadata();
    let fields: Vec<_> = meta
        .schema_descr()
        .columns()
        .iter()
        .map(|c| c.name())
        .collect();
    push(&fields)?;
    let total = meta.num_rows() as u64;
    let stage = "Indexing Parquet rows";
    control.stage(stage);
    let mut rows = 0u64;
    for row in reader.get_row_iter(None)?.with_batch_size(128) {
        control.check()?;
        let mut cells = Vec::with_capacity(fields.len());
        let mut bytes = 0;
        for (_, field) in row
            .with_context(|| format!("Parquet row {}", rows + 1))?
            .into_columns()
        {
            let value = display(field)?;
            bytes += value.len();
            ensure!(
                bytes <= MAX_BYTES,
                "Parquet row {} exceeds 8 MiB.",
                rows + 1
            );
            cells.push(value);
        }
        ensure!(cells.len() == fields.len(), "Parquet row width changed.");
        push(&cells.iter().map(String::as_str).collect::<Vec<_>>())?;
        rows += 1;
        if rows.is_multiple_of(512) {
            control.update(stage, rows, rows, total);
        }
    }
    ensure!(
        rows == total,
        "Parquet row count does not match its metadata."
    );
    Ok(())
}
