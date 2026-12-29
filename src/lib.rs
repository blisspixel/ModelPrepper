//! Preservation contracts and bounded public-source resolution.

pub mod budget;
mod buffers;
pub mod cli;
mod collection;
pub mod config;
mod discover;
pub mod download_window;
pub mod error;
mod filesystem;
pub mod fit;
mod http;
pub mod hub;
pub mod hub_discovery;
pub mod i18n;
pub mod integrity;
pub mod inventory;
mod inventory_diff;
pub mod kit;
pub mod licenses;
pub mod locator;
pub mod mcp;
mod network;
pub mod news;
mod ollama;
pub mod plan;
mod present;
mod readiness;
pub mod runner;
mod runtime;
pub mod runtime_release;
pub mod schedule;
mod scout;
pub mod settings;
mod survival;
pub mod tool_guide;
pub mod transfer;
pub mod tui;
pub mod update;
pub mod validation;
pub mod vault;
pub(crate) mod verify;
mod writer_lock;

pub use config::Config;
pub use error::{Error, Result};
pub use inventory::Inventory;
pub use plan::{Plan, build_plan, build_plan_selecting};

#[cfg(test)]
#[path = "tests/fixture.rs"]
mod fixture;
