use anyhow::{Context, Result, bail, ensure};
use rusty_grid_engine::{
    data::{Data, Export, Filter, Op, PAGE_SIZE, Page, Query, Sort, Study},
    input::{Format, Source, sample},
    jobs::Control,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::SystemTime,
};

const INITIAL_FIELDS: usize = 24;
const SEPARATORS: [u8; 4] = *b",\t;|";
const QUOTES: [Option<u8>; 3] = [Some(b'"'), Some(b'\''), None];

#[derive(Default)]
pub struct Engine {
    workspace: Arc<Mutex<Workspace>>,
    worker: Option<JoinHandle<Result<Value>>>,
    control: Control,
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.control.stop();
        if let Some(thread) = self.worker.take() {
            let _ = thread.join();
        }
    }
}

impl Engine {
    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        let op = request["op"].as_str().context("Choose an action")?;
        match op {
            "columns" | "sample" | "discard_export" => {
                ensure!(
                    self.worker.is_none(),
                    "Complete the current operation first"
                );
                let mut workspace = self
                    .workspace
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Reopen the preview after a reader failure"))?;
                return match op {
                    "columns" => workspace.columns(request),
                    "sample" => workspace.run(request, &Control::default()),
                    _ => {
                        if request["ticket"].as_u64() == Some(workspace.ticket) {
                            workspace.review = None;
                        }
                        Ok(json!(true))
                    }
                };
            }
            "cancel" => {
                self.control.stop();
                return Ok(json!(true));
            }
            "status" => {
                let worker = self.worker.as_ref().context("No operation is running")?;
                if worker.is_finished() {
                    let result = self
                        .worker
                        .take()
                        .context("Worker unavailable")?
                        .join()
                        .map_err(|_| {
                            anyhow::anyhow!("Grid stopped reading this file. Reopen the preview.")
                        })??;
                    return Ok(json!({"busy":false, "result":result}));
                }
            }
            _ => {
                ensure!(
                    self.worker.is_none(),
                    "Complete or cancel the current operation first"
                );
                self.control = Control::default();
                self.control.stage(match op {
                    "inspect" => "Inspecting file",
                    "import" => "Building a local index",
                    "apply" => "Filtering and sorting",
                    "analyze" => "Summarizing values",
                    "review_export" => "Checking CSV destination",
                    "export" => "Writing CSV",
                    _ => "Reading table",
                });
                let control = self.control.clone();
                let workspace = self.workspace.clone();
                let input = request.clone();
                self.worker = Some(thread::Builder::new().name("Grid data".into()).spawn(
                    move || {
                        let mut model = workspace.lock().map_err(|_| {
                            anyhow::anyhow!("Reopen the preview after a reader failure")
                        })?;
                        model.run(&input, &control)
                    },
                )?);
            }
        }
        let progress = self.control.progress();
        Ok(
            json!({"busy":true, "stage":progress.stage, "records":progress.records, "percent":progress.percent}),
        )
    }
}

#[derive(Default)]
struct Workspace {
    root: Option<PathBuf>,
    source: Option<Source>,
    table: Option<Data>,
    page: Option<Page>,
    inspected: u64,
    revision: u64,
    ticket: u64,
    review: Option<ExportReview>,
}

#[derive(PartialEq, Eq)]
struct Destination {
    file: same_file::Handle,
    bytes: u64,
    modified: SystemTime,
}

struct ExportReview {
    plan: Export,
    destination: Option<Destination>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Options {
    separator: usize,
    quote: usize,
    legacy: bool,
    skip: u32,
    header: bool,
    sheet: usize,
}

#[derive(Deserialize)]
struct Condition {
    field: usize,
    op: usize,
    value: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Search {
    search: String,
    conditions: Vec<Condition>,
    sort: Option<usize>,
    descending: bool,
    numeric: bool,
    sensitive: bool,
}

impl Search {
    fn query(self) -> Result<Query> {
        ensure!(self.conditions.len() <= 12, "Use up to 12 conditions");
        ensure!(
            self.search.chars().count() <= 2048,
            "Shorten the search to 2,048 characters"
        );
        let mut filters = Vec::new();
        for condition in self.conditions {
            ensure!(
                condition.value.chars().count() <= 2048,
                "Shorten the condition to 2,048 characters"
            );
            filters.push(Filter {
                field: condition.field,
                op: *Op::ALL.get(condition.op).context("Choose a comparison")?,
                value: condition.value,
            });
        }
        Ok(Query {
            search: self.search,
            filters,
            case_sensitive: self.sensitive,
            sort: self.sort.map(|field| Sort {
                field,
                numeric: self.numeric,
                descending: self.descending,
            }),
        })
    }
}

fn local(path: &Path) -> Result<()> {
    ensure!(
        crate::store::local(path) && !path.components().any(|part| part == Component::ParentDir),
        "Choose a file on a local drive"
    );
    Ok(())
}

fn destination(path: &Path, table: &Data, source: Option<&Source>) -> Result<Option<Destination>> {
    local(path)?;
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("csv")),
        "Choose a CSV filename"
    );
    let metadata = match fs::symlink_metadata(path) {
        Ok(meta) => Some(meta),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e).context("Cannot check the CSV destination"),
    };
    if let Some(meta) = &metadata {
        ensure!(
            meta.is_file(),
            "Choose a regular CSV file, not a folder or link"
        );
    }
    for input in std::iter::once(&table.info.path).chain(source.map(|s| &s.path)) {
        ensure!(
            !path.as_os_str().eq_ignore_ascii_case(input.as_os_str())
                && (metadata.is_none()
                    || !input.try_exists()?
                    || !same_file::is_same_file(path, input)?),
            "Choose another filename. Grid will not replace either input file"
        );
    }
    metadata
        .map(|meta| {
            Ok(Destination {
                file: same_file::Handle::from_path(path)?,
                bytes: meta.len(),
                modified: meta.modified()?,
            })
        })
        .transpose()
}

fn describe(source: &Source) -> Value {
    let mut value = match &source.format {
        Format::Text {
            dialect,
            sample: bytes,
        } => json!({"kind":"text",
            "separator":SEPARATORS.iter().position(|c|*c==dialect.separator),
            "sample":sample(bytes,*dialect,source.skip)}),
        Format::Book { sheets, .. } => json!({"kind":"book","sheets":sheets}),
        Format::Parquet { fields, rows } => json!({"kind":"parquet","fields":fields,"rows":rows}),
    };
    value["name"] = json!(
        source
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    value["bytes"] = json!(source.size);
    value
}

impl Workspace {
    fn columns(&self, request: &Value) -> Result<Value> {
        let page = self.page.as_ref().context("Choose a page first")?;
        ensure!(
            request["revision"].as_u64() == Some(self.revision)
                && request["offset"].as_u64() == Some(page.offset),
            "This page is out of date"
        );
        let fields: Vec<usize> = serde_json::from_value(request["fields"].clone())?;
        let count = self
            .table
            .as_ref()
            .context("Import a table first")?
            .info
            .fields
            .len();
        ensure!(
            !fields.is_empty() && fields.len() <= 64 && fields.iter().all(|&f| f < count),
            "Choose up to 64 existing fields"
        );
        let columns: Vec<_> = fields
            .iter()
            .map(|&field| {
                page.rows
                    .iter()
                    .map(|row| &row.cells[field])
                    .collect::<Vec<_>>()
            })
            .collect();
        Ok(json!(columns))
    }

    fn show(&mut self, page: Page) -> Value {
        // Keep the clipped page local. A wide table fetches the remaining columns on scroll.
        let rows: Vec<_> = page
            .rows
            .iter()
            .map(|r| {
                let end = r.cells.len().min(INITIAL_FIELDS);
                json!({"source":r.source,"cells":&r.cells[..end]})
            })
            .collect();
        let result = json!({"rows":rows,"offset":page.offset,"total":page.total,"limit":PAGE_SIZE,"revision":self.revision});
        self.page = Some(page);
        result
    }

    fn run(&mut self, r: &Value, control: &Control) -> Result<Value> {
        control.check()?;
        let op = r["op"].as_str().context("Choose an action")?;
        if op == "inspect" {
            let inputs = r["paths"].as_array().context("Choose one table")?;
            let [file] = inputs.as_slice() else {
                bail!("Choose one table at a time");
            };
            let file = PathBuf::from(file.as_str().context("Choose a file")?);
            local(&file)?;
            ensure!(
                file.symlink_metadata()?.is_file(),
                "Choose a regular file, not a folder or link"
            );
            let source = Source::inspect(file, control)?;
            if let Format::Text { sample, .. } = &source.format {
                ensure!(
                    !sample.contains(&0)
                        || sample.starts_with(&[0xff, 0xfe])
                        || sample.starts_with(&[0xfe, 0xff]),
                    "Expected delimited text. Use UTF-8, UTF-16 with a byte-order mark, or Windows-1252"
                );
            }
            let mut data = describe(&source);
            control.check()?;
            self.inspected += 1;
            data["token"] = json!(self.inspected);
            self.source = Some(source);
            self.review = None;
            return Ok(data);
        }
        if matches!(op, "sample" | "import") {
            ensure!(
                r["token"].as_u64() == Some(self.inspected),
                "Choose the file again before importing"
            );
            let mut source = self.source.as_ref().context("Choose a file first")?.clone();
            let settings: Options = serde_json::from_value(r["options"].clone())?;
            source.skip = settings.skip;
            source.header = settings.header;
            match &mut source.format {
                Format::Book { sheets, selected } => {
                    ensure!(settings.sheet < sheets.len(), "Choose a worksheet");
                    *selected = settings.sheet;
                }
                Format::Text { dialect, .. } => {
                    dialect.separator = *SEPARATORS
                        .get(settings.separator)
                        .context("Choose a separator")?;
                    dialect.quote = *QUOTES.get(settings.quote).context("Choose quoting")?;
                    dialect.windows_1252 = settings.legacy;
                }
                Format::Parquet { .. } => {
                    source.header = true;
                    source.skip = 0;
                }
            }
            if op == "sample" {
                return Ok(describe(&source));
            }
            ensure!(
                source.path.symlink_metadata()?.is_file(),
                "Choose a regular file, not a folder or link"
            );
            if self.root.is_none() {
                self.root = Some(crate::data_dir()?);
            }
            let next = Data::import(
                self.root.as_deref().context("Index folder unavailable")?,
                &source,
                control,
            )?;
            let first = next.page(0, control)?;
            control.check()?;
            let fields: Vec<_> = next
                .info
                .fields
                .iter()
                .map(|f| {
                    json!({"name":f.name,"kind":f.kind(),"filled":f.filled,"numbers":f.numbers,
                "blanks":next.info.rows-f.filled})
                })
                .collect();
            self.review = None;
            self.revision += 1;
            let mut data = self.show(first);
            data["fields"] = json!(fields);
            data["operations"] =
                json!(Op::ALL.map(|op| json!({"label":op.label(),"takesValue":op.takes_value()})));
            data["name"] = json!(
                next.info
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            );
            data["sheet"] = json!(next.info.sheet);
            self.table = Some(next);
            return Ok(data);
        }
        ensure!(
            r["revision"].as_u64() == Some(self.revision),
            "This view changed. Review it before continuing"
        );
        if op == "close" {
            self.table = None;
            self.page = None;
            self.source = None;
            self.review = None;
            self.revision += 1;
            return Ok(json!(true));
        }
        let table = self.table.as_mut().context("Import a table first")?;
        let field =
            || serde_json::from_value::<usize>(r["field"].clone()).context("Choose a column");
        match op {
            "page" => {
                let offset = r["offset"].as_u64().context("Choose a result position")?;
                let page = table.page(offset / PAGE_SIZE * PAGE_SIZE, control)?;
                control.check()?;
                Ok(self.show(page))
            }
            "cell" => Ok(json!(
                table.cell(r["row"].as_u64().context("Select a row")?, field()?)?
            )),
            "apply" => {
                let query = serde_json::from_value::<Search>(r["query"].clone())?.query()?;
                let first = table.apply(&query, control)?;
                self.review = None;
                self.revision += 1;
                Ok(self.show(first))
            }
            "analyze" => {
                let study = Study {
                    field: field()?,
                    group: serde_json::from_value(r["group"].clone())?,
                };
                let report = table.analyze(study, control)?;
                let metric = |n: Option<f64>| match n {
                    Some(value) if !value.is_finite() => json!("Overflow"),
                    _ => json!(n),
                };
                let metrics = |n: f64| metric((report.numbers > 0).then_some(n));
                let groups: Vec<Value> = report
                    .groups
                    .iter()
                    .map(|g| {
                        json!({"label":g.value,"rows":g.rows,"numbers":g.numbers,
                    "sum":metric(g.sum),"mean":metric(g.mean)})
                    })
                    .collect();
                Ok(
                    json!({"rows":report.rows,"blanks":report.blanks,"numbers":report.numbers,
                    "other":report.rows-report.numbers-report.blanks,
                    "min":metrics(report.min),"max":metrics(report.max),"sum":metrics(report.sum),"mean":metrics(report.mean),"groups":groups}),
                )
            }
            "review_export" => {
                let path = PathBuf::from(r["path"].as_str().context("Choose a local CSV file")?);
                let fields: Vec<usize> = serde_json::from_value(r["fields"].clone())?;
                ensure!(
                    !fields.is_empty()
                        && fields.len() <= table.info.fields.len()
                        && fields.iter().all(|&i| i < table.info.fields.len())
                        && fields.iter().collect::<HashSet<_>>().len() == fields.len(),
                    "Select one or more distinct fields"
                );
                let target = destination(&path, table, self.source.as_ref())?;
                let plan = Export {
                    path,
                    fields,
                    bom: r["bom"] == true,
                    protect_formulas: r["protect"] != false,
                };
                control.check()?;
                self.ticket += 1;
                let detail = json!({"ticket":self.ticket,"path":plan.path,
                    "existing":target.as_ref().map(|d|d.bytes),"fields":plan.fields.len(),
                    "rows":self.page.as_ref().context("Choose a table")?.total,
                    "protect":plan.protect_formulas,"bom":plan.bom});
                self.review = Some(ExportReview {
                    plan,
                    destination: target,
                });
                Ok(detail)
            }
            "export" => {
                ensure!(
                    r["ticket"].as_u64() == Some(self.ticket) && r["confirmed"] == true,
                    "Review the CSV destination and confirm the export"
                );
                let review = self.review.take().context("Review the export again")?;
                ensure!(
                    review.destination.is_none() || r["replace"] == true,
                    "Confirm replacing the existing CSV"
                );
                write_csv(table, self.source.as_ref(), review, control)?;
                Ok(json!(true))
            }
            _ => bail!("Unknown Grid action"),
        }
    }
}

fn write_csv(
    table: &Data,
    source: Option<&Source>,
    review: ExportReview,
    control: &Control,
) -> Result<()> {
    let ExportReview {
        plan,
        destination: original,
    } = review;
    let path = plan.path.clone();
    // Materialize the entire CSV beside the destination before rechecking the reviewed file.
    let pending = tempfile::Builder::new()
        .prefix(".grid-preview-")
        .suffix(".csv")
        .tempfile_in(path.parent().context("Choose an output directory")?)?
        .into_temp_path();
    table.export(
        &Export {
            path: pending.to_path_buf(),
            ..plan
        },
        control,
    )?;
    ensure!(
        destination(&path, table, source)? == original,
        "The CSV destination changed. Review it again"
    );
    control.check()?;
    if original.is_some() {
        drop(original);
        pending
            .persist(path)
            .context("Cannot replace the reviewed CSV. Close it in other apps and try again")?;
    } else {
        pending
            .persist_noclobber(path)
            .context("Could not create this CSV. Choose an unused name")?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "format_tests.rs"]
mod format_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(name: &str) -> Self {
            let dir = std::env::current_dir()
                .unwrap()
                .join(format!(".grid-{name}-{}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        fn import(&self, model: &mut Workspace, bytes: &str) -> Result<Value> {
            model.root = Some(self.0.clone());
            let file = self.0.join("fixture.csv");
            fs::write(&file, bytes)?;
            let control = Control::default();
            let info = model.run(&json!({"op":"inspect","paths":[file]}), &control)?;
            model.run(&json!({"op":"import","token":info["token"],"options":{"separator":info["separator"],"header":true}}),&control)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn filtered_groups_and_export_cover_more_than_one_page() -> Result<()> {
        let fixture = Fixture::new("groups");
        let mut model = Workspace::default();
        let mut csv = "name;value\n".to_owned();
        for i in 1..=300 {
            csv.push_str(&format!("=Test;{i}\n"));
        }
        let opened = fixture.import(&mut model, &csv)?;
        assert_eq!(opened["total"], 300);
        assert_eq!(opened["rows"].as_array().unwrap().len(), PAGE_SIZE as usize);
        let control = Control::default();
        let next = model.run(
            &json!({"op":"page","revision":opened["revision"],"offset":PAGE_SIZE+8}),
            &control,
        )?;
        assert_eq!(next["rows"][0]["source"], PAGE_SIZE + 1);
        let filtered=model.run(&json!({"op":"apply","revision":model.revision,
            "query":{"sort":1,"numeric":true,"descending":true,"conditions":[{"field":1,"op":7,"value":"20"}]}}),&control)?;
        assert_eq!(filtered["total"], 280);
        assert_eq!(filtered["rows"][0]["source"], 300);
        let analysis = model.run(
            &json!({"op":"analyze","field":1,"group":0,"revision":model.revision}),
            &control,
        )?;
        assert_eq!(analysis["groups"][0]["mean"], 160.5);
        let output = fixture.0.join("report.csv");
        let plan = model.run(
            &json!({"op":"review_export","path":output,"fields":[0,1],"revision":model.revision}),
            &control,
        )?;
        assert_eq!(plan["rows"], 280);
        let export = json!({"op":"export","ticket":plan["ticket"],"confirmed":true,"revision":model.revision});
        model.run(&export, &control)?;
        assert!(model.run(&export, &control).is_err());
        let text = fs::read_to_string(output)?;
        assert_eq!(text.lines().count(), 281);
        assert!(text.contains("'=Test,100\r\n"));
        Ok(())
    }
    #[test]
    fn projected_columns_are_limited_to_the_current_page_and_view() -> Result<()> {
        let fixture = Fixture::new("wide");
        let mut model = Workspace::default();
        let headers = (0..80)
            .map(|i| format!("h{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let values = (0..80)
            .map(|i| format!("v{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let page = fixture.import(&mut model, &format!("{headers}\n{values}"))?;
        assert_eq!(page["fields"].as_array().unwrap().len(), 80);
        assert!(page["rows"][0]["cells"].as_array().unwrap().len() < 80);
        let mut request = json!({"revision":model.revision,"offset":0,"fields":[79,4]});
        assert_eq!(model.columns(&request)?, json!([["v79"], ["v4"]]));
        request["offset"] = json!(PAGE_SIZE);
        assert!(model.columns(&request).is_err());
        request["offset"] = json!(0);
        request["fields"] = json!([80]);
        assert!(model.columns(&request).is_err());
        let files = [fixture.0.join("fixture.csv"), fixture.0.join("other.csv")];
        assert!(
            model
                .run(&json!({"op":"inspect","paths":files}), &Control::default())
                .is_err()
        );
        assert_eq!(model.inspected, 1);
        Ok(())
    }
    #[test]
    fn aborted_replacement_and_invalid_filter_keep_current_index() -> Result<()> {
        let fixture = Fixture::new("cancel");
        let mut model = Workspace::default();
        fixture.import(&mut model, "a,b\nfirst,2")?;
        let control = Control::default();
        let source = fixture.0.join("change.csv");
        fs::write(&source, "x,y\nnext,3")?;
        let info = model.run(&json!({"op":"inspect","paths":[source]}), &control)?;
        fs::write(&source, "x,y\nchanged,4")?;
        assert!(
            model
                .run(
                    &json!({"op":"import","token":info["token"],"options":{"header":true}}),
                    &control
                )
                .is_err()
        );
        assert!(
            model
                .run(
                    &json!({"op":"apply","revision":model.revision,"query":{"sort":9}}),
                    &control
                )
                .is_err()
        );
        let cancel = Control::default();
        cancel.stop();
        assert!(
            model
                .run(&json!({"op":"close","revision":model.revision}), &cancel)
                .is_err()
        );
        let cell = model.run(
            &json!({"op":"cell","revision":model.revision,"field":0,"row":1}),
            &control,
        )?;
        assert_eq!(cell, "first");
        Ok(())
    }

    #[test]
    fn replacement_requires_review_and_preserves_changed_destinations_and_inputs() -> Result<()> {
        let fixture = Fixture::new("replace");
        let mut model = Workspace::default();
        fixture.import(&mut model, "name,value\nexample,9\n")?;
        let control = Control::default();
        let input = fixture.0.join("fixture.csv");
        let alias = fixture.0.join("alias.csv");
        fs::hard_link(&input, &alias)?;
        let output = fixture.0.join("existing.csv");
        fs::write(&output, "old")?;
        let review = |path: &Path| json!({"op":"review_export","path":path,"revision":1,"fields":[1,0],"bom":true});
        for path in [&input, &alias] {
            assert!(model.run(&review(path), &control).is_err());
        }
        let request = |plan: &Value| json!({"op":"export","ticket":plan["ticket"],"confirmed":true,"replace":true,"revision":1});
        let plan = model.run(&review(&output), &control)?;
        assert_eq!(plan["existing"], 3);
        let mut write = request(&plan);
        write["replace"] = json!(false);
        assert!(model.run(&write, &control).is_err());
        assert_eq!(fs::read_to_string(&output)?, "old");
        let first = model.run(&review(&output), &control)?;
        fs::write(&output, "different")?;
        assert!(model.run(&request(&first), &control).is_err());
        assert_eq!(fs::read_to_string(&output)?, "different");
        let last = model.run(&review(&output), &control)?;
        assert!(model.run(&request(&first), &control).is_err());
        model.run(&request(&last), &control)?;
        assert_eq!(
            fs::read_to_string(output)?,
            "\u{feff}value,name\r\n9,example\r\n"
        );
        assert_eq!(fs::read_to_string(input)?, "name,value\nexample,9\n");
        Ok(())
    }

    #[test]
    fn sample_changes_and_failed_handoff_do_not_replace_an_inspected_text_source() -> Result<()> {
        let fixture = Fixture::new("text");
        let mut model = Workspace {
            root: Some(fixture.0.clone()),
            ..Default::default()
        };
        let input = fixture.0.join("legacy.tsv");
        let bad = fixture.0.join("other.csv");
        fs::write(
            &input,
            b"Title\r\nPlace\tMessage\r\nCaf\xe9\t'wide\tvalue'\r\n",
        )?;
        fs::write(&bad, b"\0\0\0")?;
        let control = Control::default();
        let inspect = model.run(&json!({"op":"inspect","paths":[input]}), &control)?;
        assert!(
            model
                .run(&json!({"op":"inspect","paths":[bad]}), &control)
                .is_err()
        );
        let mut run = json!({"op":"sample","token":inspect["token"],"options":{"separator":1,"quote":1,"legacy":true,"header":true,"skip":1}});
        let sample = model.run(&run, &control)?;
        assert_eq!(sample["sample"][1], json!(["Café", "wide value"]));
        run["op"] = json!("import");
        let page = model.run(&run, &control)?;
        assert_eq!(page["fields"].as_array().unwrap().len(), 2);
        let value = model.run(
            &json!({"op":"cell","row":1,"field":1,"revision":model.revision}),
            &control,
        )?;
        assert_eq!(value, "wide\tvalue");
        Ok(())
    }

    #[test]
    fn mixed_fields_and_numeric_overflow_are_distinguishable_from_missing_values() -> Result<()> {
        let fixture = Fixture::new("analysis");
        let mut model = Workspace::default();
        let page = fixture.import(&mut model, "field,group\n1e308,A\n1e308,A\n,B\nword,B\n")?;
        assert_eq!(page["fields"][0]["blanks"], 1);
        let result = model.run(
            &json!({"op":"analyze","field":0,"group":1,"revision":model.revision}),
            &Control::default(),
        )?;
        assert_eq!(result["other"], 1);
        assert_eq!(result["sum"], "Overflow");
        assert_eq!(result["groups"][0]["sum"], "Overflow");
        assert!(result["groups"][1]["sum"].is_null());
        Ok(())
    }
}
