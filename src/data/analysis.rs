use super::{Control, Data, clip, number};
use anyhow::Result;

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Study {
    pub field: usize,
    pub group: Option<usize>,
}

#[derive(Debug, Default)]
pub struct Group {
    pub value: String,
    pub rows: u64,
    pub numbers: u64,
    pub sum: Option<f64>,
    pub mean: Option<f64>,
}

#[derive(Debug, Default)]
pub struct Report {
    pub study: Study,
    pub rows: u64,
    pub blanks: u64,
    pub numbers: u64,
    pub min: f64,
    pub max: f64,
    pub sum: f64,
    pub mean: f64,
    pub groups: Vec<Group>,
}

impl Data {
    pub fn analyze(&self, study: Study, control: &Control) -> Result<Report> {
        let Study { field, group } = study;
        self.check_field(field)?;
        if let Some(g) = group {
            self.check_field(g)?;
        }
        let mut report = Report {
            study,
            ..Default::default()
        };
        let from = Self::from(self.mapped);
        let stage = "Summarizing values";
        control.stage(stage);
        self.interruptible(control, || {
            let mut stmt = self.db.prepare(&format!("SELECT c{field} FROM {from}"))?;
            let mut rows = stmt.query([])?;
            let mut correction = 0.;
            while let Some(row) = rows.next()? {
                control.check()?;
                let text = row.get_ref(0)?.as_str()?;
                report.rows += 1;
                if text.trim().is_empty() {
                    report.blanks += 1;
                } else if let Some(n) = number(text) {
                    report.numbers += 1;
                    if report.numbers == 1 {
                        report.min = n;
                        report.max = n;
                    } else {
                        report.min = report.min.min(n);
                        report.max = report.max.max(n);
                    }
                    // Compensate for roundoff when adding many small values.
                    let y = n - correction;
                    let total = report.sum + y;
                    correction = (total - report.sum) - y;
                    report.sum = total;
                }
                if report.rows.is_multiple_of(512) {
                    control.update(stage, report.rows, report.rows, self.count);
                }
            }
            if report.numbers > 0 {
                report.mean = report.sum / report.numbers as f64;
            }
            if let Some(g) = group {
                control.stage("Grouping matching rows");
                let sql = format!(
                    "SELECT c{g}, count(*), count(grid_number(c{field})),
                            sum(grid_number(c{field})), avg(grid_number(c{field}))
                     FROM {from} GROUP BY c{g} ORDER BY count(*) DESC, c{g} LIMIT 50"
                );
                let mut stmt = self.db.prepare(&sql)?;
                let mut groups = stmt.query([])?;
                while let Some(row) = groups.next()? {
                    report.groups.push(Group {
                        value: clip(row.get_ref(0)?.as_str()?),
                        rows: row.get(1)?,
                        numbers: row.get(2)?,
                        sum: row.get(3)?,
                        mean: row.get(4)?,
                    });
                }
            }
            Ok(())
        })?;
        Ok(report)
    }
}
