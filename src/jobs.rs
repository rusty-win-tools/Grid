use crate::{
    data::{Data, Export, Info, Page, Query, Report, Study},
    input::Source,
};
use anyhow::{Context, Result, bail};
use pulse_ui::{Latest, egui};
use std::{
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub enum Job {
    Inspect(PathBuf),
    Import(Source),
    Apply(Query),
    Page(u64),
    Cell { row: u64, field: usize },
    Analyze(Study),
    Export(Export),
    Close,
}

impl Job {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Inspect(_) => "Reading file information",
            Self::Import(_) => "Building local index",
            Self::Apply(_) => "Filtering and ordering rows",
            Self::Page(_) => "Reading rows",
            Self::Cell { .. } => "Reading cell",
            Self::Analyze(_) => "Summarizing values",
            Self::Export(_) => "Writing CSV",
            Self::Close => "Closing table",
        }
    }
}

pub enum Output {
    Inspected(Source),
    Opened(Info, Page),
    Applied(Query, Page),
    Page(Page),
    Cell {
        row: u64,
        field: usize,
        value: String,
    },
    Analyzed(Report),
    Saved(PathBuf),
    Closed,
}

#[derive(Default)]
pub struct Progress {
    pub stage: &'static str,
    pub records: u64,
    pub fraction: Option<f32>,
}

pub struct Control {
    pub cancel: Arc<AtomicBool>,
    progress: Arc<Latest<Progress>>,
    last: Cell<Option<Instant>>,
}

impl Control {
    pub fn new(ctx: &egui::Context) -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Latest::new(ctx),
            last: Cell::new(None),
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> Result<()> {
        if self.cancelled() {
            bail!("Cancelled");
        }
        Ok(())
    }

    pub fn stage(&self, stage: &'static str) {
        self.last.set(None);
        self.update(stage, 0, 0, 0);
    }

    pub fn update(&self, stage: &'static str, records: u64, done: u64, total: u64) {
        if self
            .last
            .get()
            .is_some_and(|t| t.elapsed() < Duration::from_millis(100))
        {
            return;
        }
        self.last.set(Some(Instant::now()));
        self.progress.post(Progress {
            stage,
            records,
            fraction: (total > 0).then(|| (done as f64 / total as f64).min(1.) as f32),
        });
    }
}

fn execute(job: Job, root: &Path, data: &mut Option<Data>, control: &Control) -> Result<Output> {
    control.check()?;
    let table = || data.as_ref().context("Open a table first.");
    Ok(match job {
        Job::Inspect(path) => Output::Inspected(Source::inspect(path, control)?),
        Job::Import(source) => {
            let next = Data::import(root, &source, control)?;
            let first = next.page(0, control)?;
            control.check()?;
            let info = next.info.clone();
            *data = Some(next);
            Output::Opened(info, first)
        }
        Job::Apply(query) => {
            let first = data
                .as_mut()
                .context("Open a table first.")?
                .apply(&query, control)?;
            Output::Applied(query, first)
        }
        Job::Page(offset) => Output::Page(table()?.page(offset, control)?),
        Job::Cell { row, field } => Output::Cell {
            row,
            field,
            value: table()?.cell(row, field)?,
        },
        Job::Analyze(study) => Output::Analyzed(table()?.analyze(study, control)?),
        Job::Export(plan) => {
            table()?.export(&plan, control)?;
            Output::Saved(plan.path)
        }
        Job::Close => {
            *data = None;
            Output::Closed
        }
    })
}

// A single owner for the database, with at most one request and one coalesced
// progress snapshot. Closing the receiver also drops the private disk index.
pub struct Worker {
    send: Option<mpsc::SyncSender<Job>>,
    thread: Option<thread::JoinHandle<()>>,
    done: Arc<Latest<Result<Output>>>,
    progress: Arc<Latest<Progress>>,
    cancel: Arc<AtomicBool>,
    pub running: Option<Instant>,
    pub status: Progress,
}

impl Worker {
    pub fn new(root: PathBuf, ctx: &egui::Context) -> Self {
        let control = Control::new(ctx);
        let cancel = control.cancel.clone();
        let progress = control.progress.clone();
        let done = Latest::new(ctx);
        let result = done.clone();
        let (send, requests) = mpsc::sync_channel::<Job>(1);
        let thread = thread::Builder::new()
            .name("Grid data".into())
            .spawn(move || {
                let mut data = None;
                for job in requests {
                    control.stage(job.label());
                    let answer = catch_unwind(AssertUnwindSafe(|| {
                        execute(job, &root, &mut data, &control)
                    }))
                    .unwrap_or_else(|_| {
                        bail!("The reader stopped unexpectedly. Check the file format and try another file.")
                    });
                    result.post(answer);
                }
            })
            .ok();
        Self {
            send: Some(send),
            thread,
            cancel,
            done,
            progress,
            running: None,
            status: Progress::default(),
        }
    }

    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    pub fn stopping(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn start(&mut self, job: Job) -> Result<()> {
        if self.busy() {
            bail!("Finish or cancel the current operation first.");
        }
        self.cancel.store(false, Ordering::Relaxed);
        self.status = Progress {
            stage: job.label(),
            ..Default::default()
        };
        self.send
            .as_ref()
            .context("Grid is closing.")?
            .try_send(job)
            .map_err(|_| anyhow::anyhow!("The data worker is unavailable. Restart Grid."))?;
        self.running = Some(Instant::now());
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Result<Output>> {
        if let Some(progress) = self.progress.take() {
            self.status = progress;
        }
        let output = self.done.take()?;
        self.running = None;
        Some(output)
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
        self.send.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
