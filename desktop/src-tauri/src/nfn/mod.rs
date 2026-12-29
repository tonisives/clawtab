//! Durable local requests and the daemon's notification surface.
mod alerts;
mod card_handler;
pub mod cli;
mod files;
pub mod native;
pub mod remote;
mod service;
pub mod settings;
mod store;
mod todos;
pub mod templates;
pub mod types;

pub(crate) use service::resolve_source;
pub use service::{initialize, service, viewed_pane, Service};
pub use types::*;
