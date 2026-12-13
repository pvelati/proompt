//! Proompt: a local-first, model-aware instruction engineering CLI.
//!
//! The library exposes the business logic used by the `proompt` binary so
//! that it stays independent of command-line parsing.

#![forbid(unsafe_code)]

pub mod bench;
pub mod bundle;
pub mod calibrate;
pub mod config;
pub mod error;
pub mod hash;
pub mod history;
pub mod input;
pub mod judge;
pub mod model;
pub mod optimizer;
pub mod output;
pub mod provider;
pub mod search;
pub mod suite;
pub mod tier;
pub mod tokens;
pub mod validation;

pub use error::{Error, Result};

/// Crate version reported in machine-readable output.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Version of the documented JSON output schema (see `docs/JSON_SCHEMA.md`).
pub const JSON_SCHEMA_VERSION: &str = "1";
