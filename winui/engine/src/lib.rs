// The classic data module's internal test driver depends on its GUI worker.
// The binary tests exercise the compiled library with the preview control instead.
#[cfg(not(test))]
#[path = r"..\..\..\src\data\mod.rs"]
pub mod data;
#[path = r"..\..\..\src\input\mod.rs"]
pub mod input;
pub mod jobs;
