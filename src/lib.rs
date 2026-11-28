//! Core library for `gutcheck`.
//!
//! The CLI (`src/main.rs`) and the MCP server are thin front ends over this
//! crate. See `docs/language-and-distribution.md`.

pub mod api;
pub mod auth;
mod checks;
pub mod client;
pub mod config;
pub mod error;

pub use auth::{KeySource, KeyStore, resolve_api_key};
pub use checks::{MAX_BODY_BYTES, MAX_CHOICE_OPTIONS, MAX_SCORE_LEVELS, check_body_size};
pub use client::Client;
pub use config::{Overrides, Settings, parse_duration};
pub use error::Error;
