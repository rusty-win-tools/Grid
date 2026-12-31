use super::{CheckedFile, Control, Format, MAX_BYTES, MAX_FIELDS, Push};
use anyhow::{Context, Result, bail, ensure};
use csv_core::ReadRecordResult;
use encoding_rs_io::DecodeReaderBytesBuilder;
use std::{
    cell::Cell,
    fs::File,
    io::{self, BufRead, BufReader, Read},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dialect {
    pub separator: u8,
    pub quote: Option<u8>,
    pub windows_1252: bool,
}

fn decode(input: impl Read, windows_1252: bool) -> impl Read {
    DecodeReaderBytesBuilder::new()
        .utf8_passthru(true)
        .strip_bom(true)
        .encoding(windows_1252.then_some(encoding_rs::WINDOWS_1252))
        .build(input)
}

fn preview_reader(input: &[u8], dialect: Dialect) -> csv::Reader<impl Read + '_> {
    csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .quote(dialect.quote.unwrap_or(b'"'))
        .quoting(dialect.quote.is_some())
        .delimiter(dialect.separator)
        .from_reader(decode(input, dialect.windows_1252))
}

// Only the first 64 KiB are sampled. Prefer a consistent field count across
// logical records, rather than counting separators inside quoted strings.
pub(super) fn inspect(file: File, tsv: bool) -> Result<Format> {
    let mut sample = Vec::new();
    file.take(64 * 1024).read_to_end(&mut sample)?;
    let mut dialect = Dialect {
        separator: if tsv { b'\t' } else { b',' },
        quote: Some(b'"'),
        windows_1252: false,
    };
    let mut best = (0, 0);
    for separator in [dialect.separator, b',', b'\t', b';', b'|'] {
        let trial = Dialect {
            separator,
            ..dialect
        };
        let mut frequency = [0u32; MAX_FIELDS + 1];
        for row in preview_reader(&sample, trial).byte_records().take(32) {
            let width = row?.len().min(MAX_FIELDS);
            if width > 1 {
                frequency[width] += 1;
                if (frequency[width], width) > best {
                    best = (frequency[width], width);
                    dialect = trial;
                }
            }
        }
    }
    Ok(Format::Text { dialect, sample })
}

pub fn sample(input: &[u8], dialect: Dialect, skip: u32) -> Vec<Vec<String>> {
    preview_reader(input, dialect)
        .byte_records()
        .skip(skip as usize)
        .take(5)
        .flatten()
        .map(|record| {
            record
                .iter()
                .take(12)
                .map(|s| {
                    String::from_utf8_lossy(s)
                        .chars()
                        .take(96)
                        .collect::<String>()
                        .replace(['\r', '\n', '\t'], " ")
                })
                .collect()
        })
        .collect()
}

struct Counting<'a> {
    input: CheckedFile<'a>,
    bytes: &'a Cell<u64>,
}

impl Read for Counting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.input.read(buf)?;
        self.bytes.set(self.bytes.get() + n as u64);
        Ok(n)
    }
}

pub(super) fn read(
    file: File,
    size: u64,
    dialect: Dialect,
    control: &Control,
    push: &mut Push<'_>,
) -> Result<()> {
    let bytes = Cell::new(0);
    let source = Counting {
        input: CheckedFile { file, control },
        bytes: &bytes,
    };
    let mut input = BufReader::with_capacity(128 * 1024, decode(source, dialect.windows_1252));
    let mut parser = csv_core::ReaderBuilder::new()
        .delimiter(dialect.separator)
        .quote(dialect.quote.unwrap_or(b'"'))
        .quoting(dialect.quote.is_some())
        .build();
    let mut output = vec![0u8; 16 * 1024];
    let mut ends = [0usize; MAX_FIELDS + 1];
    let (mut used, mut fields, mut records) = (0, 0, 0u64);
    let stage = "Indexing delimited records";
    control.stage(stage);
    loop {
        control.check()?;
        let (state, consumed, written, count) =
            parser.read_record(input.fill_buf()?, &mut output[used..], &mut ends[fields..]);
        input.consume(consumed);
        used += written;
        fields += count;
        ensure!(
            fields <= MAX_FIELDS,
            "Record {} exceeds {MAX_FIELDS} fields. Check the separator and quotes.",
            records + 1
        );
        match state {
            ReadRecordResult::End => break,
            ReadRecordResult::InputEmpty => continue,
            ReadRecordResult::OutputEndsFull => bail!("Too many fields in this record."),
            ReadRecordResult::OutputFull => {
                ensure!(
                    output.len() <= MAX_BYTES,
                    "Record {} exceeds 8 MiB. Check the quote and separator settings.",
                    records + 1
                );
                output.resize((output.len() * 2).min(MAX_BYTES + 1), 0);
            }
            ReadRecordResult::Record => {
                records += 1;
                let mut cells = Vec::with_capacity(fields);
                let mut start = 0;
                for &end in &ends[..fields] {
                    let text = std::str::from_utf8(&output[start..end]).with_context(|| {
                        format!(
                            "Record {records} is not UTF-8. Try Windows-1252 or convert to UTF-8."
                        )
                    })?;
                    cells.push(text);
                    start = end;
                }
                push(&cells).with_context(|| format!("Cannot index record {records}"))?;
                used = 0;
                fields = 0;
                if records.is_multiple_of(512) {
                    control.update(stage, records, bytes.get(), size);
                }
            }
        }
    }
    Ok(())
}
