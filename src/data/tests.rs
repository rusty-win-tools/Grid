mod formats;

use super::*;
use crate::{
    input::{Format, Source},
    jobs::{Job, Output, Worker},
};
use pulse_ui::egui;
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    time::{Duration, Instant},
};

fn fixture_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(".grid-test-")
        .tempdir_in(".")
        .unwrap()
}

fn control() -> Control {
    Control::new(&egui::Context::default())
}

fn fixture(dir: &Path, name: &str, bytes: impl AsRef<[u8]>) -> Source {
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    Source::inspect(path, &control()).unwrap()
}

fn exported(path: &Path) -> Vec<Vec<String>> {
    csv::ReaderBuilder::new()
        .has_headers(false)
        .from_path(path)
        .unwrap()
        .records()
        .map(|row| row.unwrap().iter().map(str::to_owned).collect())
        .collect()
}

#[test]
fn million_rows_can_jump_sort_group_and_export_beyond_the_snapshot() -> Result<()> {
    const LAST: u64 = 1_000_007;
    let dir = fixture_dir();
    let path = dir.path().join("series.CSV");
    {
        let mut stream = BufWriter::new(File::create(&path)?);
        writeln!(stream, "id;region")?;
        for n in 1..=LAST {
            writeln!(
                stream,
                "{n};{}",
                if n.is_multiple_of(2) { "NE" } else { "SW" }
            )?;
        }
        stream.flush()?;
    }
    let ctrl = control();
    let source = Source::inspect(path, &ctrl)?;
    let mut data = Data::import(dir.path(), &source, &ctrl)?;
    let cache = data._cache.path().to_owned();
    assert!(cache.join("table.sqlite").is_file());
    assert_eq!(data.info.rows, LAST);
    assert_eq!(data.page(0, &ctrl)?.rows.len(), PAGE_SIZE as usize);
    let end = data.page(1_000_000, &ctrl)?;
    assert_eq!(end.rows.len(), 7);
    assert_eq!(end.rows[6].cells, ["1000007", "SW"]);
    let q = Query {
        filters: vec![Filter {
            field: 0,
            op: Op::AtLeast,
            value: "990000".to_owned(),
        }],
        sort: Some(Sort {
            field: 0,
            numeric: true,
            descending: true,
        }),
        ..Default::default()
    };
    let first = data.apply(&q, &ctrl)?;
    assert_eq!(first.total, 10008);
    assert_eq!(first.rows[0].source, LAST);
    assert_eq!(data.page(10007, &ctrl)?.rows[0].cells, ["990000", "NE"]);
    let summary = data.analyze(
        Study {
            field: 0,
            group: Some(1),
        },
        &ctrl,
    )?;
    assert_eq!((summary.numbers, summary.mean), (10008, 995003.5));
    assert_eq!(summary.groups[0].value, "NE");
    assert_eq!(summary.groups[0].rows, 5004);
    assert_eq!(summary.groups[1].mean, Some(995004.0));
    let path = dir.path().join("filtered.csv");
    data.export(
        &Export {
            path: path.clone(),
            fields: vec![0],
            protect_formulas: false,
            bom: false,
        },
        &ctrl,
    )?;
    let out = exported(&path);
    assert_eq!(out.len(), 10009);
    assert_eq!(out[0], ["id"]);
    assert_eq!(out[1], ["1000007"]);
    assert_eq!(out[10008], ["990000"]);

    // Interrupt during an executing SQL scan, not before the command starts.
    let flag = ctrl.cancel.clone();
    data.db
        .create_scalar_function("grid_fold", 1, FunctionFlags::SQLITE_UTF8, move |ctx| {
            flag.store(true, Ordering::Relaxed);
            ctx.get::<String>(0)
        })?;
    assert!(
        data.apply(
            &Query {
                search: "none".into(),
                ..Default::default()
            },
            &ctrl
        )
        .is_err()
    );
    assert!(ctrl.cancelled());
    ctrl.cancel.store(false, Ordering::Relaxed);
    assert_eq!(data.page(10007, &ctrl)?.rows[0].cells, ["990000", "NE"]);
    assert_eq!(data.apply(&Query::default(), &ctrl)?.total, LAST);
    drop(data);
    assert!(!cache.exists());
    Ok(())
}

#[test]
fn numeric_and_text_conditions_do_not_treat_invalid_values_as_zero() -> Result<()> {
    let dir = fixture_dir();
    let ctrl = control();
    let source = fixture(
        dir.path(),
        "mixed.csv",
        "Group,Value,group,,notes\nÅ,0,a,,100%\nå,10,b,,u\nÅ,2,c,,100%\nÅ,NaN,d,,\nÅ, ,e,,\nÅ,bad,f,,\n",
    );
    let mut data = Data::import(dir.path(), &source, &ctrl)?;
    assert_eq!(data.info.fields[2].name, "group (2)");
    assert_eq!(data.info.fields[3].name, "Field 4");
    let mut q = Query {
        search: "å".into(),
        filters: vec![Filter {
            field: 1,
            op: Op::AtLeast,
            value: "0".into(),
        }],
        sort: Some(Sort {
            field: 1,
            numeric: true,
            descending: false,
        }),
        ..Default::default()
    };
    let result = data.apply(&q, &ctrl)?;
    assert_eq!(
        result.rows.iter().map(|r| r.source).collect::<Vec<_>>(),
        [1, 3, 2]
    );
    q.case_sensitive = true;
    assert_eq!(data.apply(&q, &ctrl)?.total, 1);
    q.search = "%".into();
    assert_eq!(data.apply(&q, &ctrl)?.total, 2);
    q.filters[0].value = "infinite".into();
    assert!(data.apply(&q, &ctrl).is_err());
    assert_eq!(data.page(0, &ctrl)?.total, 2);
    q.search.clear();
    q.filters[0].op = Op::Empty;
    assert_eq!(data.apply(&q, &ctrl)?.rows[0].source, 5);
    q.filters.clear();
    let sorted = data.apply(&q, &ctrl)?;
    assert_eq!(
        sorted.rows.iter().map(|r| r.source).collect::<Vec<_>>(),
        [1, 3, 2, 4, 5, 6]
    );
    let report = data.analyze(
        Study {
            field: 1,
            group: Some(0),
        },
        &ctrl,
    )?;
    assert_eq!((report.numbers, report.blanks, report.mean), (3, 1, 4.));
    assert_eq!((report.min, report.max, report.sum), (0., 10., 12.));
    assert_eq!(report.groups[0].numbers, 2);
    assert_eq!(report.groups[1].sum, Some(10.));
    q.search = "' OR 1=1 --".into();
    assert_eq!(data.apply(&q, &ctrl)?.total, 0);
    assert_eq!(data.analyze(Study::default(), &ctrl)?.rows, 0);
    Ok(())
}

#[test]
fn tsv_and_other_dialects_handle_skips_sparse_fields_unicode_and_quotes() -> Result<()> {
    let dir = fixture_dir();
    let ctrl = control();
    let mut source = fixture(
        dir.path(),
        "data.tsv",
        "\u{feff}skip\nname\tlabel\none\t'a\ttab\nand ''quotes'''\ntwo\nthree\t3\textra",
    );
    source.skip = 1;
    let Format::Text { dialect, sample } = &mut source.format else {
        unreachable!()
    };
    assert_eq!(dialect.separator, b'\t');
    dialect.quote = Some(b'\'');
    assert_eq!(
        crate::input::sample(sample, *dialect, 1)[0],
        ["name", "label"]
    );
    let data = Data::import(dir.path(), &source, &ctrl)?;
    assert_eq!(data.info.rows, 3);
    assert_eq!(data.cell(1, 1)?, "a\ttab\nand 'quotes'");
    assert_eq!(data.page(0, &ctrl)?.rows[1].cells, ["two", "", ""]);
    assert_eq!(data.cell(3, 2)?, "extra");
    let mut cp = fixture(dir.path(), "ansi.csv", b"Caf\xe9|\"x\"\r\n");
    assert!(Data::import(dir.path(), &cp, &ctrl).is_err());
    let Format::Text { dialect, .. } = &mut cp.format else {
        unreachable!()
    };
    dialect.windows_1252 = true;
    dialect.quote = None;
    cp.header = false;
    let ansi = Data::import(dir.path(), &cp, &ctrl)?;
    assert_eq!(ansi.page(0, &ctrl)?.rows[0].cells, ["Café", "\"x\""]);
    let u16s: Vec<_> = "\u{feff}first,second\n猫,🐾\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let utf16 = fixture(dir.path(), "unicode.csv", u16s);
    assert_eq!(Data::import(dir.path(), &utf16, &ctrl)?.cell(1, 1)?, "🐾");
    Ok(())
}

#[test]
fn export_retains_full_cells_and_refuses_source_aliases_and_cancelled_writes() -> Result<()> {
    let dir = fixture_dir();
    let ctrl = control();
    let value = "ä".repeat(90_000);
    let content = format!("=label,amount,memo\n=1+1,-123,\"{value}\nsecond, line\"\n");
    let source = fixture(dir.path(), "source.csv", &content);
    let data = Data::import(dir.path(), &source, &ctrl)?;
    assert!(data.page(0, &ctrl)?.rows[0].cells[2].ends_with('…'));
    assert_eq!(data.cell(1, 2)?, format!("{value}\nsecond, line"));
    let mut plan = Export {
        path: dir.path().join("alias.csv"),
        fields: vec![2, 0, 1],
        protect_formulas: true,
        bom: true,
    };
    fs::hard_link(&source.path, &plan.path)?;
    assert!(data.export(&plan, &ctrl).is_err());
    assert_eq!(fs::read_to_string(&source.path)?, content);
    plan.path = dir.path().join("result.csv");
    fs::write(&plan.path, "keep this")?;
    ctrl.cancel.store(true, Ordering::Relaxed);
    assert!(data.export(&plan, &ctrl).is_err());
    assert_eq!(fs::read_to_string(&plan.path)?, "keep this");
    ctrl.cancel.store(false, Ordering::Relaxed);
    data.export(&plan, &ctrl)?;
    let csv = exported(&plan.path);
    assert_eq!(csv[0], ["memo", "'=label", "amount"]);
    assert_eq!(csv[1][0], data.cell(1, 2)?);
    assert_eq!(csv[1][1], "'=1+1");
    assert_eq!(csv[1][2], "-123");
    plan.protect_formulas = false;
    data.export(&plan, &ctrl)?;
    assert_eq!(exported(&plan.path)[1][1], "=1+1");
    Ok(())
}

#[test]
fn rejects_changed_invalid_and_oversize_sources_and_cooperatively_stops() -> Result<()> {
    let dir = fixture_dir();
    let ctrl = control();
    let source = fixture(dir.path(), "one.csv", "a,b\n1,2\n3,4\n");
    let mut seen = 0;
    let interrupted = source.read(&ctrl, |_| {
        seen += 1;
        ctrl.cancel.store(true, Ordering::Relaxed);
        Ok(())
    });
    assert!(interrupted.is_err());
    assert_eq!(seen, 1);
    ctrl.cancel.store(false, Ordering::Relaxed);
    fs::write(&source.path, "changed")?;
    assert!(Data::import(dir.path(), &source, &ctrl).is_err());
    assert!(Source::inspect(dir.path().join("bad.json"), &ctrl).is_err());
    let too_wide = fixture(dir.path(), "wide.csv", "a,".repeat(MAX_FIELDS));
    assert!(Data::import(dir.path(), &too_wide, &ctrl).is_err());
    let huge = fixture(dir.path(), "huge.csv", "a".repeat(MAX_BYTES + 1));
    assert!(Data::import(dir.path(), &huge, &ctrl).is_err());
    assert!(fs::read_dir(dir.path())?.all(|e| e.unwrap().path().is_file()));
    Ok(())
}

fn finish(worker: &mut Worker) -> Result<Output> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(answer) = worker.poll() {
            return answer;
        }
        ensure!(Instant::now() < deadline, "Worker response timed out.");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn worker_keeps_last_good_table_after_failed_replacement() -> Result<()> {
    let dir = fixture_dir();
    let first = fixture(dir.path(), "first.csv", "City\nCalgary\n");
    let invalid = fixture(dir.path(), "broken.csv", b"name\n\xff\xfe\n");
    let mut worker = Worker::new(dir.path().to_owned(), &egui::Context::default());
    worker.start(Job::Import(first))?;
    assert!(worker.start(Job::Close).is_err());
    assert!(matches!(finish(&mut worker)?, Output::Opened(..)));
    worker.start(Job::Import(invalid))?;
    assert!(finish(&mut worker).is_err());
    worker.start(Job::Cell { row: 1, field: 0 })?;
    assert!(matches!(finish(&mut worker)?, Output::Cell { value, .. } if value == "Calgary"));
    worker.start(Job::Close)?;
    assert!(matches!(finish(&mut worker)?, Output::Closed));
    assert!(fs::read_dir(dir.path())?.all(|e| e.unwrap().path().is_file()));
    Ok(())
}
