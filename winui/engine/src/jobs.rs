use anyhow::{Result, ensure};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default, Clone)]
pub struct Control {
    pub cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<Progress>>,
}

#[derive(Default, Copy, Clone)]
pub struct Progress {
    pub stage: &'static str,
    pub records: u64,
    pub percent: Option<f64>,
}

impl Control {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "Operation cancelled");
        Ok(())
    }
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn stage(&self, stage: &'static str) {
        self.update(stage, 0, 0, 0);
    }
    pub fn update(&self, stage: &'static str, records: u64, done: u64, total: u64) {
        if let Ok(mut progress) = self.progress.lock() {
            *progress = Progress {
                stage,
                records,
                percent: (total > 0).then(|| (100. * done as f64 / total as f64).min(100.)),
            };
        }
    }
    pub fn progress(&self) -> Progress {
        self.progress.lock().map(|v| *v).unwrap_or_default()
    }
}
