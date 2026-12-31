use super::{Control, Data, Page, number};
use anyhow::{Context, Result, ensure};
use rusqlite::{params_from_iter, types::Value};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Op {
    #[default]
    Contains,
    Excludes,
    Equals,
    NotEqual,
    Starts,
    Empty,
    Filled,
    Above,
    AtLeast,
    Below,
    AtMost,
    NumberEquals,
}

impl Op {
    pub const ALL: [Self; 12] = [
        Self::Contains,
        Self::Excludes,
        Self::Equals,
        Self::NotEqual,
        Self::Starts,
        Self::Empty,
        Self::Filled,
        Self::Above,
        Self::AtLeast,
        Self::Below,
        Self::AtMost,
        Self::NumberEquals,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Contains => "Contains",
            Self::Excludes => "Does not contain",
            Self::Equals => "Text equals",
            Self::NotEqual => "Text differs",
            Self::Starts => "Starts with",
            Self::Empty => "Is blank",
            Self::Filled => "Is not blank",
            Self::Above => "Greater than",
            Self::AtLeast => "At least",
            Self::Below => "Less than",
            Self::AtMost => "At most",
            Self::NumberEquals => "Number equals",
        }
    }

    pub fn takes_value(self) -> bool {
        !matches!(self, Self::Empty | Self::Filled)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub field: usize,
    pub op: Op,
    pub value: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sort {
    pub field: usize,
    pub numeric: bool,
    pub descending: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub search: String,
    pub filters: Vec<Filter>,
    pub sort: Option<Sort>,
    pub case_sensitive: bool,
}

impl Query {
    pub fn active(&self) -> bool {
        !self.search.is_empty() || !self.filters.is_empty() || self.sort.is_some()
    }

    fn text(&self, column: &str) -> String {
        if self.case_sensitive {
            column.to_string()
        } else {
            format!("grid_fold({column})")
        }
    }

    fn bind_text(&self, s: &str) -> Value {
        Value::Text(if self.case_sensitive {
            s.to_owned()
        } else {
            s.to_lowercase()
        })
    }
}

impl Data {
    // The only identifiers generated here are checked column numbers. Data,
    // headings and search strings never become part of the SQL source.
    fn selection(&self, query: &Query) -> Result<(String, Vec<Value>)> {
        let mut terms = Vec::new();
        let mut params = Vec::new();
        if !query.search.is_empty() {
            params.push(query.bind_text(&query.search));
            let predicates: Vec<_> = (0..self.info.fields.len())
                .map(|i| format!("instr({},?1)>0", query.text(&format!("c{i}"))))
                .collect();
            terms.push(format!("({})", predicates.join(" OR ")));
        }
        for (idx, filter) in query.filters.iter().enumerate() {
            self.check_field(filter.field)?;
            let col = format!("c{}", filter.field);
            let text = query.text(&col);
            let param = format!("?{}", params.len() + 1);
            let op = filter.op;
            if op.takes_value() {
                ensure!(
                    !filter.value.is_empty(),
                    "Enter a value for condition {}.",
                    idx + 1
                );
            }
            let term = match op {
                Op::Empty => format!("grid_blank({col})"),
                Op::Filled => format!("NOT grid_blank({col})"),
                Op::Contains | Op::Excludes | Op::Starts | Op::Equals | Op::NotEqual => {
                    params.push(query.bind_text(&filter.value));
                    match op {
                        Op::Contains => format!("instr({text},{param})>0"),
                        Op::Excludes => format!("instr({text},{param})=0"),
                        Op::Starts => format!("instr({text},{param})=1"),
                        Op::Equals => format!("{text}={param}"),
                        _ => format!("{text}<>{param}"),
                    }
                }
                _ => {
                    let symbol = match op {
                        Op::Above => ">",
                        Op::AtLeast => ">=",
                        Op::Below => "<",
                        Op::AtMost => "<=",
                        _ => "=",
                    };
                    let value = number(&filter.value)
                        .with_context(|| format!("Condition {} needs a finite number.", idx + 1))?;
                    params.push(Value::Real(value));
                    format!("grid_number({col}){symbol}{param}")
                }
            };
            terms.push(term);
        }
        let mut sql = String::from("INSERT INTO visible(source) SELECT rowid FROM grid");
        if !terms.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&terms.join(" AND "));
        }
        if let Some(sort) = query.sort {
            self.check_field(sort.field)?;
            let col = format!("c{}", sort.field);
            let direction = if sort.descending { "DESC" } else { "ASC" };
            let key = if sort.numeric {
                format!("grid_number({col}) IS NULL, grid_number({col})")
            } else {
                query.text(&col)
            };
            sql.push_str(&format!(" ORDER BY {key} {direction}, rowid"));
        } else {
            sql.push_str(" ORDER BY rowid");
        }
        Ok((sql, params))
    }

    pub fn apply(&mut self, query: &Query, control: &Control) -> Result<Page> {
        control.check()?;
        let mapped = query.active();
        let (sql, params) = self.selection(query)?;
        // A dense, disk-backed row-id map permits direct jumps to late result
        // pages. Build and read the first page before replacing the old map.
        let tx = self.db.unchecked_transaction()?;
        let count = self.interruptible(control, || {
            tx.execute_batch("DROP TABLE IF EXISTS visible")?;
            if !mapped {
                return Ok(self.info.rows);
            }
            tx.execute_batch("CREATE TABLE visible(source INTEGER NOT NULL)")?;
            tx.execute(&sql, params_from_iter(params))?;
            Ok(
                tx.query_row("SELECT coalesce(max(rowid),0) FROM visible", [], |row| {
                    row.get(0)
                })?,
            )
        })?;
        let page = self.read_page(0, mapped, count, control)?;
        control.check()?;
        tx.commit()?;
        self.mapped = mapped;
        self.count = count;
        Ok(page)
    }
}
