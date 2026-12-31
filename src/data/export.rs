use super::{Control, Data, number};
use anyhow::{Context, Result, ensure};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

pub struct Export {
    pub path: PathBuf,
    pub fields: Vec<usize>,
    pub protect_formulas: bool,
    pub bom: bool,
}

fn write_cell(writer: &mut csv::Writer<impl Write>, value: &str, protect: bool) -> Result<()> {
    if protect
        && (value.trim_start().starts_with(['=', '+', '-', '@'])
            || value.starts_with(['\t', '\r', '\n']))
        && number(value).is_none()
    {
        writer.write_field(format!("'{value}"))?;
    } else {
        writer.write_field(value)?;
    }
    Ok(())
}

impl Data {
    pub fn export(&self, plan: &Export, control: &Control) -> Result<()> {
        control.check()?;
        ensure!(
            !plan.fields.is_empty(),
            "Select at least one field to export."
        );
        ensure!(
            plan.path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("csv")),
            "Choose a file ending in .csv."
        );
        ensure!(
            plan.path != self.info.path
                && (!plan.path.try_exists()?
                    || !self.info.path.try_exists()?
                    || !same_file::is_same_file(&plan.path, &self.info.path)?),
            "Choose a different name. Grid will not replace the source file."
        );
        let mut columns = Vec::new();
        for &idx in &plan.fields {
            self.check_field(idx)?;
            columns.push(format!("c{idx}"));
        }
        let parent = plan
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut pending = tempfile::Builder::new()
            .prefix(".grid-")
            .suffix(".partial")
            .tempfile_in(parent)
            .context("Cannot create a file in the selected folder.")?;
        if plan.bom {
            pending.write_all(b"\xef\xbb\xbf")?;
        }
        let mut writer = csv::WriterBuilder::new()
            .terminator(csv::Terminator::CRLF)
            .from_writer(&mut pending);
        for &idx in &plan.fields {
            write_cell(
                &mut writer,
                &self.info.fields[idx].name,
                plan.protect_formulas,
            )?;
        }
        writer.write_record(None::<&str>)?;
        let sql = format!(
            "SELECT {} FROM {} ORDER BY {}",
            columns.join(","),
            Self::from(self.mapped),
            Self::position(self.mapped)
        );
        let mut stmt = self.db.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        let mut written = 0u64;
        while let Some(row) = rows.next()? {
            control.check()?;
            for idx in 0..plan.fields.len() {
                write_cell(
                    &mut writer,
                    row.get_ref(idx)?.as_str()?,
                    plan.protect_formulas,
                )?;
            }
            writer.write_record(None::<&str>)?;
            written += 1;
            if written.is_multiple_of(512) {
                control.update("Writing CSV", written, written, self.count);
            }
        }
        ensure!(written == self.count, "The export row count changed.");
        writer.flush()?;
        drop(writer);
        pending.as_file().sync_all()?;
        control.check()?;
        pending
            .persist(&plan.path)
            .context("Cannot publish the CSV. Close it in other apps and try again.")?;
        Ok(())
    }
}
