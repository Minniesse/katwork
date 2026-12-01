#![allow(
    clippy::disallowed_methods,
    reason = "Test fixtures drain SQL; lock probes hold their own connections"
)]
//! The verification pass, its evidence report, the ready job and the reload (SP2a Task 12).
#[path = "support/files.rs"]
mod files;
#[allow(dead_code)]
mod support;

#[path = "evidence_pass/harness.rs"]
mod harness;
#[path = "evidence_pass/report.rs"]
mod report;
#[path = "evidence_pass/schema.rs"]
mod schema;
