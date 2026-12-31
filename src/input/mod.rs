mod delimited;
mod parquet;
mod workbook;

use crate::jobs::Control;
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File},
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub use delimited::{Dialect, sample};

pub const EXTENSIONS: &[&str] = &[
    "csv", "tsv", "xlsx", "xls", "xlsb", "xlsm", "ods", "parquet",
];
pub const MAX_FIELDS: usize = 512;
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
pub enum Format {
    Text {
        dialect: Dialect,
        sample: Vec<u8>,
    },
    Book {
        sheets: Vec<String>,
        selected: usize,
    },
    Parquet {
        fields: Vec<String>,
        rows: u64,
    },
}

#[derive(Clone, Debug)]
pub struct Source {
    pub path: PathBuf,
    pub size: u64,
    pub format: Format,
    pub header: bool,
    pub skip: u32,
    modified: Option<SystemTime>,
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

type Push<'a> = dyn FnMut(&[&str]) -> Result<()> + 'a;

impl Source {
    pub fn inspect(path: PathBuf, control: &Control) -> Result<Self> {
        let ext = extension(&path);
        ensure!(
            EXTENSIONS.contains(&ext.as_str()),
            "Open one CSV, TSV, XLSX, XLS, XLSB, XLSM, ODS or Parquet file."
        );
        let file = File::open(&path).with_context(|| format!("Cannot open {}", path.display()))?;
        let metadata = file.metadata()?;
        ensure!(metadata.is_file(), "Choose a file, not a folder.");
        ensure!(metadata.len() > 0, "This file is empty.");
        let format = match ext.as_str() {
            "csv" | "tsv" => delimited::inspect(file, ext == "tsv")?,
            "parquet" => parquet::inspect(file, control)?,
            _ => workbook::inspect(file, &ext, control)
                .context("Cannot read this workbook. Check its format and remove any password.")?,
        };
        control.check()?;
        Ok(Self {
            path,
            size: metadata.len(),
            modified: metadata.modified().ok(),
            format,
            header: true,
            skip: 0,
        })
    }

    pub fn sheet(&self) -> Option<&str> {
        if let Format::Book { sheets, selected } = &self.format {
            sheets.get(*selected).map(String::as_str)
        } else {
            None
        }
    }

    fn check_unchanged(&self, meta: &fs::Metadata) -> Result<()> {
        ensure!(
            meta.len() == self.size && meta.modified().ok() == self.modified,
            "The file changed. Open it again to read the new version."
        );
        Ok(())
    }

    pub fn read(
        &self,
        control: &Control,
        mut push: impl FnMut(&[&str]) -> Result<()>,
    ) -> Result<()> {
        control.check()?;
        let file = File::open(&self.path)
            .with_context(|| format!("Cannot reopen {}", self.path.display()))?;
        self.check_unchanged(&file.metadata()?)?;
        let mut skipped = 0;
        let mut accept = |values: &[&str]| {
            if skipped < self.skip {
                skipped += 1;
                Ok(())
            } else {
                push(values)
            }
        };
        match &self.format {
            Format::Text { dialect, .. } => {
                delimited::read(file, self.size, *dialect, control, &mut accept)?;
            }
            Format::Book { .. } => {
                let Some(sheet) = self.sheet() else {
                    bail!("Select a worksheet.");
                };
                workbook::read(file, &extension(&self.path), sheet, control, &mut accept)
                    .with_context(|| format!("Cannot read worksheet “{sheet}”"))?;
            }
            Format::Parquet { .. } => parquet::read(file, control, &mut accept)?,
        }
        control.check()?;
        self.check_unchanged(&fs::metadata(&self.path)?)
    }
}

struct CheckedFile<'a> {
    file: File,
    control: &'a Control,
}

impl Read for CheckedFile<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.control.cancelled() {
            return Err(io::Error::other("Cancelled"));
        }
        self.file.read(buf)
    }
}

impl Seek for CheckedFile<'_> {
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}
