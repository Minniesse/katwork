#![deny(clippy::allow_attributes, clippy::allow_attributes_without_reason)]
// Clippy can skip assembled attribute spans. Forbid the reader-type lint as well,
// so rustc rejects expanded waivers of lint groups that contain it.
#![forbid(clippy::disallowed_types)]

pub mod agent;
pub mod artifacts;
pub mod auth;
pub mod chat;
pub mod config;
pub mod db;
pub mod docs;
pub mod error;
pub mod events;
pub mod evidence;
pub mod fence;
pub mod ids;
pub mod jobs;
pub mod models;
pub mod pipeline;
pub mod policy;
pub mod runtime;
pub mod team;
pub mod tenancy;
pub mod types;
