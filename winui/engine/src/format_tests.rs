use anyhow::Result;
use rusty_grid_engine::{
    data::{Data, Study},
    input::{Format, Source},
    jobs::Control,
};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};

#[path = r"..\..\..\src\data\tests\formats.rs"]
mod formats;

fn fixture_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(".grid-format-")
        .tempdir_in(".")
        .unwrap()
}

fn control() -> Control {
    Control::default()
}
