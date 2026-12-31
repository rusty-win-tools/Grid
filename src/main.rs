#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod data;
mod input;
mod jobs;

fn main() {
    pulse_ui::run("Grid", app::Grid::new);
}
