#![allow(
    clippy::disallowed_methods,
    reason = "Test fixtures drain SQL; lock probes hold their own connections"
)]
//! The verification pass, its evidence report, the ready job and the reload (SP2a Task 12).
#[path = "support/files.rs"]
mod files;
#[path = "support/ooxml.rs"]
mod ooxml;
#[path = "support/pdf_build.rs"]
mod pdf_build;
#[path = "support/pool.rs"]
mod pool;
#[allow(dead_code)]
mod support;

#[path = "evidence_pass/cap.rs"]
mod cap;
#[path = "evidence_pass/deletion.rs"]
mod deletion;
#[path = "evidence_pass/hardening.rs"]
mod hardening;
#[path = "evidence_pass/harness.rs"]
mod harness;
#[path = "evidence_pass/hostile.rs"]
mod hostile;
#[path = "evidence_pass/report.rs"]
mod report;
#[path = "evidence_pass/schema.rs"]
mod schema;
#[path = "evidence_pass/snapshot.rs"]
mod snapshot;
#[path = "evidence_pass/sources.rs"]
mod sources;
#[path = "evidence_pass/tool.rs"]
mod tool;
#[path = "evidence_pass/worker.rs"]
mod worker;
