mod analysis;
mod export;
mod query;
#[cfg(test)]
mod tests;

use crate::{
    input::{MAX_BYTES, MAX_FIELDS, Source},
    jobs::Control,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, Statement, functions::FunctionFlags};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

pub use analysis::{Report, Study};
pub use export::Export;
pub use query::{Filter, Op, Query, Sort};

pub const PAGE_SIZE: u64 = 256;

#[derive(Clone, Debug)]
pub struct Column {
    pub name: String,
    pub filled: u64,
    pub numbers: u64,
}

impl Column {
    pub fn numeric(&self) -> bool {
        self.numbers > 0 && self.numbers == self.filled
    }

    pub fn kind(&self) -> &'static str {
        if self.filled == 0 {
            "Blank"
        } else if self.numeric() {
            "Number"
        } else if self.numbers == 0 {
            "Text"
        } else {
            "Mixed"
        }
    }
}

#[derive(Clone, Debug)]
pub struct Info {
    pub path: PathBuf,
    pub sheet: Option<String>,
    pub fields: Vec<Column>,
    pub rows: u64,
}

pub struct Row {
    pub source: u64,
    pub cells: Vec<String>,
}

pub struct Page {
    pub offset: u64,
    pub total: u64,
    pub rows: Vec<Row>,
}

pub struct Data {
    db: Connection,
    pub info: Info,
    mapped: bool,
    count: u64,
    // Fields are dropped in declaration order: close SQLite before cleanup.
    _cache: tempfile::TempDir,
}

fn number(text: &str) -> Option<f64> {
    text.trim().parse().ok().filter(|n: &f64| n.is_finite())
}

fn clip(text: &str) -> String {
    const LIMIT: usize = 160;
    let mut preview = text[..text.floor_char_boundary(LIMIT)].replace(['\r', '\n', '\t'], " ");
    if text.len() > LIMIT {
        preview.push('…');
    }
    preview
}

fn field_name(index: usize, raw: &str, taken: &mut HashSet<String>) -> String {
    let mut base = raw.trim().replace(['\r', '\n', '\t'], " ");
    if base.is_empty() {
        base = format!("Field {}", index + 1);
    }
    let mut name = base.clone();
    let mut suffix = 2;
    while !taken.insert(name.to_lowercase()) {
        name = format!("{base} ({suffix})");
        suffix += 1;
    }
    name
}

struct Indexer<'a> {
    db: &'a Connection,
    insert: Option<Statement<'a>>,
    fields: Vec<Column>,
    names: HashSet<String>,
    rows: u64,
    header: bool,
}

impl Indexer<'_> {
    fn push(&mut self, values: &[&str]) -> Result<()> {
        ensure!(
            (1..=MAX_FIELDS).contains(&values.len()),
            "Expected 1–{MAX_FIELDS} fields."
        );
        ensure!(
            values.iter().map(|v| v.len()).sum::<usize>() <= MAX_BYTES,
            "Record exceeds 8 MiB."
        );
        if values.len() > self.fields.len() {
            self.widen(values)?;
        }
        if self.header {
            self.header = false;
            return Ok(());
        }
        let insert = self.insert.as_mut().context("No fields to import.")?;
        for (i, field) in self.fields.iter_mut().enumerate() {
            let text = values.get(i).copied().unwrap_or_default();
            if !text.trim().is_empty() {
                field.filled += 1;
                field.numbers += u64::from(number(text).is_some());
            }
            insert.raw_bind_parameter(i + 1, text)?;
        }
        insert.raw_execute()?;
        self.rows += 1;
        Ok(())
    }

    fn widen(&mut self, values: &[&str]) -> Result<()> {
        self.insert = None;
        let old = self.fields.len();
        let mut columns = Vec::new();
        for (i, value) in values.iter().enumerate().skip(old) {
            let name = if self.header { *value } else { "" };
            ensure!(
                name.len() <= 1024,
                "Header {} exceeds 1 KiB. Turn off column names to import it as data.",
                i + 1
            );
            self.fields.push(Column {
                name: field_name(i, name, &mut self.names),
                filled: 0,
                numbers: 0,
            });
            columns.push(format!("c{i} TEXT NOT NULL DEFAULT ''"));
        }
        // A short header or an initially sparse worksheet must not discard
        // columns discovered later. SQLite supplies blanks for earlier rows.
        if old == 0 {
            self.db
                .execute_batch(&format!("CREATE TABLE grid({})", columns.join(",")))?;
        } else {
            for column in columns {
                self.db
                    .execute_batch(&format!("ALTER TABLE grid ADD COLUMN {column}"))?;
            }
        }
        let params = vec!["?"; values.len()].join(",");
        self.insert = Some(
            self.db
                .prepare(&format!("INSERT INTO grid VALUES({params})"))?,
        );
        Ok(())
    }
}

impl Data {
    pub fn import(root: &Path, source: &Source, control: &Control) -> Result<Self> {
        control.check()?;
        let cache = tempfile::Builder::new()
            .prefix("grid-index-")
            .tempdir_in(root)
            .context("Cannot create the local index folder.")?;
        let mut db = Connection::open(cache.path().join("table.sqlite"))?;
        db.execute_batch(
            "PRAGMA cache_size=-16384;
             PRAGMA temp_store=FILE;
             PRAGMA synchronous=OFF;
             PRAGMA locking_mode=EXCLUSIVE;",
        )?;
        let flags = || FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
        db.create_scalar_function("grid_number", 1, flags(), |ctx| {
            Ok(ctx.get_raw(0).as_str().ok().and_then(number))
        })?;
        db.create_scalar_function("grid_fold", 1, flags(), |ctx| {
            Ok(ctx.get_raw(0).as_str().unwrap_or_default().to_lowercase())
        })?;
        db.create_scalar_function("grid_blank", 1, flags(), |ctx| {
            Ok(ctx
                .get_raw(0)
                .as_str()
                .unwrap_or_default()
                .trim()
                .is_empty())
        })?;
        let tx = db.transaction()?;
        let (fields, rows) = {
            let mut indexer = Indexer {
                db: &tx,
                insert: None,
                fields: Vec::new(),
                names: HashSet::new(),
                rows: 0,
                header: source.header,
            };
            source.read(control, |row| indexer.push(row))?;
            ensure!(
                !indexer.fields.is_empty(),
                "No records to import. Check the sheet or number of skipped rows."
            );
            (indexer.fields, indexer.rows)
        };
        control.check()?;
        control.stage("Finishing index");
        tx.commit()?;
        Ok(Self {
            db,
            info: Info {
                path: source.path.clone(),
                sheet: source.sheet().map(str::to_owned),
                fields,
                rows,
            },
            mapped: false,
            count: rows,
            _cache: cache,
        })
    }

    fn check_field(&self, field: usize) -> Result<()> {
        ensure!(
            field < self.info.fields.len(),
            "Field not found in this table."
        );
        Ok(())
    }

    fn interruptible<T>(
        &self,
        control: &Control,
        operation: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        control.check()?;
        let flag = control.cancel.clone();
        self.db
            .progress_handler(4096, Some(move || flag.load(Ordering::Relaxed)));
        let result = operation();
        self.db.progress_handler(0, None::<fn() -> bool>);
        control.check()?;
        result
    }

    fn from(mapped: bool) -> &'static str {
        if mapped {
            "visible v JOIN grid d ON d.rowid=v.source"
        } else {
            "grid d"
        }
    }

    fn position(mapped: bool) -> &'static str {
        if mapped { "v.rowid" } else { "d.rowid" }
    }

    pub fn page(&self, offset: u64, control: &Control) -> Result<Page> {
        self.read_page(offset, self.mapped, self.count, control)
    }

    fn read_page(&self, offset: u64, mapped: bool, total: u64, control: &Control) -> Result<Page> {
        control.check()?;
        let offset = offset.min(total.saturating_sub(1));
        let from = Self::from(mapped);
        let pos = Self::position(mapped);
        let mut stmt = self.db.prepare(&format!(
            "SELECT d.rowid, d.* FROM {from} WHERE {pos}>?1 ORDER BY {pos} LIMIT {PAGE_SIZE}"
        ))?;
        let mut cursor = stmt.query([offset])?;
        let mut rows = Vec::new();
        while let Some(row) = cursor.next()? {
            control.check()?;
            let mut cells = Vec::with_capacity(self.info.fields.len());
            for i in 1..=self.info.fields.len() {
                cells.push(clip(row.get_ref(i)?.as_str()?));
            }
            rows.push(Row {
                source: row.get(0)?,
                cells,
            });
        }
        Ok(Page {
            offset,
            total,
            rows,
        })
    }

    pub fn cell(&self, row: u64, field: usize) -> Result<String> {
        self.check_field(field)?;
        Ok(self.db.query_row(
            &format!("SELECT c{field} FROM grid WHERE rowid=?1"),
            [row],
            |row| row.get(0),
        )?)
    }
}
