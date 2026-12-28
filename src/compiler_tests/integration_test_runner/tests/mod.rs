//! Self-tests grouped by integration test runner ownership.
//!
//! Each child module keeps the helpers and assertions for one runner concern
//! close to the code it protects.

use super::{EXPECT_FILE_NAME, INPUT_DIR_NAME};
use std::fs;
use std::path::PathBuf;

mod assertions;
mod execution;
mod expectations;
mod fixture;
mod manifest;
mod policy;
mod rendered_output;
mod reporting;
mod runner;
mod selection;
mod synthetic_build_results;
mod terse_reporting;
mod wasm_baseline;

/// Keep the temporary directory alive until the caller finishes reading the case.
#[track_caller]
fn write_fixture(source: &str, expectation_source: &str) -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().expect("should create fixture temp dir");
    let case_root = temp.path().join("case");
    let input_root = case_root.join(INPUT_DIR_NAME);
    fs::create_dir_all(&input_root).expect("should create fixture input directory");
    fs::write(input_root.join("@entry.moth"), source).expect("should write fixture source");
    fs::write(case_root.join(EXPECT_FILE_NAME), expectation_source)
        .expect("should write expect file");
    (temp, case_root)
}
