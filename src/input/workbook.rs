use super::{CheckedFile, Control, Format, MAX_BYTES, MAX_FIELDS, Push};
use anyhow::{Context, Result, ensure};
use calamine::{
    Cell, Data, DataRef, Ods, Reader, SheetType, SheetVisible, Sheets, Xls, Xlsb, Xlsx,
};
use std::{fs::File, io::BufReader};

type Book<'a> = Sheets<BufReader<CheckedFile<'a>>>;

fn open<'a>(file: File, ext: &str, control: &'a Control) -> Result<Book<'a>> {
    control.stage("Reading workbook metadata");
    let mut reader = BufReader::new(CheckedFile { file, control });
    if ext == "xls" {
        ensure!(
            reader.get_ref().file.metadata()?.len() <= 64 * 1024 * 1024,
            "Legacy XLS files over 64 MiB must be converted to XLSX or CSV."
        );
        return Ok(Sheets::Xls(Xls::new(reader)?));
    }
    // These parts are loaded in memory by the workbook reader. The much
    // larger XLSX/XLSB worksheet streams are not subject to this size test.
    {
        let mut zip = zip::ZipArchive::new(&mut reader)?;
        let mut metadata = 0u64;
        for i in 0..zip.len() {
            let entry = zip.by_index_raw(i)?;
            let name = entry.name()?.to_ascii_lowercase();
            if ext == "ods" && name == "content.xml" {
                ensure!(
                    entry.size() <= 64 * 1024 * 1024,
                    "ODS content exceeds 64 MiB expanded. Convert to XLSX or CSV."
                );
            }
            if name.ends_with("sharedstrings.xml")
                || name.ends_with("sharedstrings.bin")
                || name.ends_with("styles.xml")
                || name.ends_with("styles.bin")
            {
                metadata = metadata.saturating_add(entry.size());
            }
        }
        ensure!(
            metadata <= 192 * 1024 * 1024,
            "Workbook shared strings and styles exceed 192 MiB expanded. Save as CSV first."
        );
    }
    Ok(match ext {
        "xlsb" => Sheets::Xlsb(Xlsb::new(reader)?),
        "ods" => Sheets::Ods(Ods::new(reader)?),
        _ => Sheets::Xlsx(Xlsx::new(reader)?),
    })
}

pub(super) fn inspect(file: File, ext: &str, control: &Control) -> Result<Format> {
    let book = open(file, ext, control)?;
    let mut sheets = Vec::new();
    let mut first_visible = None;
    for sheet in book.sheets_metadata() {
        if sheet.typ == SheetType::WorkSheet {
            if sheet.visible == SheetVisible::Visible {
                first_visible.get_or_insert(sheets.len());
            }
            sheets.push(sheet.name.clone());
        }
    }
    ensure!(!sheets.is_empty(), "No worksheets found.");
    Ok(Format::Book {
        sheets,
        selected: first_visible.unwrap_or(0),
    })
}

fn display(cell: &Data) -> String {
    if let Data::DateTime(date) = cell {
        if date.is_duration() {
            if let Some(duration) = date.as_duration() {
                return duration.to_string();
            }
        } else if let Some(time) = date.as_datetime() {
            if time.time() == Default::default() {
                return time.date().to_string();
            }
            return time.to_string();
        }
    }
    cell.to_string()
}

fn emit(row: &[String], push: &mut Push<'_>) -> Result<()> {
    if row.iter().any(|s| !s.is_empty()) {
        push(&row.iter().map(String::as_str).collect::<Vec<_>>())?;
    }
    Ok(())
}

fn stream<'a>(
    mut next: impl FnMut() -> Result<Option<Cell<DataRef<'a>>>>,
    last: u32,
    control: &Control,
    push: &mut Push<'_>,
) -> Result<()> {
    let stage = "Indexing worksheet rows";
    control.stage(stage);
    let mut current = 0;
    let mut row = Vec::new();
    let mut bytes = 0;
    while let Some(cell) = next()? {
        control.check()?;
        let (r, c) = cell.get_position();
        if r != current {
            ensure!(r > current, "The worksheet row order is invalid.");
            emit(&row, push).with_context(|| format!("Row {}", current + 1))?;
            row.clear();
            current = r;
            bytes = 0;
            let total = if last > 0 { u64::from(last) + 1 } else { 0 };
            control.update(stage, r.into(), r.into(), total);
        }
        let value = match cell.get_value() {
            DataRef::Empty => continue,
            DataRef::SharedString(s) => (*s).to_owned(),
            DataRef::String(s) => s.clone(),
            other => display(&other.clone().into()),
        };
        if value.is_empty() {
            continue;
        }
        let col = c as usize;
        ensure!(
            col < MAX_FIELDS,
            "Row {} extends beyond {MAX_FIELDS} fields.",
            r + 1
        );
        bytes += value.len();
        ensure!(bytes <= MAX_BYTES, "Row {} exceeds 8 MiB.", r + 1);
        if row.len() <= col {
            row.resize_with(col + 1, String::new);
        }
        row[col] = value;
    }
    emit(&row, push)
}

pub(super) fn read(
    file: File,
    ext: &str,
    sheet: &str,
    control: &Control,
    push: &mut Push<'_>,
) -> Result<()> {
    let mut book = open(file, ext, control)?;
    match &mut book {
        Sheets::Xlsx(xlsx) => {
            let mut cells = xlsx.worksheet_cells_reader(sheet)?;
            let last = cells.dimensions().end.0;
            stream(|| Ok(cells.next_cell()?), last, control, push)
        }
        Sheets::Xlsb(xlsb) => {
            let mut cells = xlsb.worksheet_cells_reader(sheet)?;
            let last = cells.dimensions().end.0;
            stream(|| Ok(cells.next_cell()?), last, control, push)
        }
        Sheets::Xls(_) | Sheets::Ods(_) => {
            let range = book.worksheet_range(sheet)?;
            let width = range.width();
            ensure!(
                width <= MAX_FIELDS,
                "This sheet exceeds {MAX_FIELDS} fields."
            );
            let stage = "Indexing worksheet rows";
            control.stage(stage);
            for (idx, raw) in range.rows().enumerate() {
                control.check()?;
                let row: Vec<_> = raw.iter().map(display).collect();
                emit(&row, push)?;
                control.update(stage, idx as u64, idx as u64, range.height() as u64);
            }
            Ok(())
        }
    }
}
