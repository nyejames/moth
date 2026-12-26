//! Dev server entry point and module map.
//!
//! WHAT: exposes `run_dev_server` and the CLI option contract. `server` owns startup,
//! `build_loop` owns builds and publication, `watch` owns change detection, `static_files` owns
//! request-path and artifact routing, and `http` owns responses and bounded runtime-report
//! validation and deduplication. `state` stores the report ledger and published state. `sse`
//! announces generations, `error_page` renders failures and `dev_client` installs page hooks.
//!
//! A fresh worker builds and writes without the host-state lock. After success the host captures
//! artifact bytes outside the lock and publishes the snapshot with its metadata under one lock.
//! HTTP captures response data under the lock and sends after releasing it. SSE announces the
//! latest published attempt. See build-system-design.md's Development entry-error
//! reports and compiler-data-layout-design.md's Tooling host isolation for the contracts.

mod build_loop;
mod dev_client;
mod error_page;
mod http;
mod server;
mod sse;
mod state;
mod static_files;
mod watch;

/// Site-local paths which the development server answers itself.
pub(crate) const EVENTS_ENDPOINT: &str = "/__moth/events";
pub(crate) const PING_ENDPOINT: &str = "/__moth/ping";
pub(crate) const RUNTIME_REPORT_ENDPOINT: &str = "/__moth/runtime-report";
pub(crate) const RESERVED_ENDPOINTS: [&str; 3] =
    [EVENTS_ENDPOINT, PING_ENDPOINT, RUNTIME_REPORT_ENDPOINT];

pub use server::run_dev_server;

use crate::compiler_frontend::build_config::BuildConfigInputSet;

// The validation/path helpers remain production-private; integration-style unit tests exercise
// them through this narrow re-export instead of making the runtime API wider.
#[cfg(test)]
pub(crate) use build_loop::capture_served_artifacts;
#[cfg(test)]
pub(crate) use server::{resolve_dev_runtime_paths, validate_dev_entry_path};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevServerOptions {
    pub host: String,
    pub port: u16,
    pub poll_interval_ms: u64,
    /// The explicit typed build-config inputs this dev command started with.
    ///
    /// They ride the shared bootstrap state on every initial and watch-triggered rebuild so
    /// the server keeps one set of explicit inputs for its whole lifetime.
    pub(crate) inputs: BuildConfigInputSet,
}

impl DevServerOptions {
    /// Attach the explicit build-config inputs selected by the CLI parser.
    pub fn with_inputs(mut self, inputs: BuildConfigInputSet) -> Self {
        self.inputs = inputs;
        self
    }
}

impl Default for DevServerOptions {
    fn default() -> Self {
        Self {
            host: String::from("127.0.0.1"),
            port: 6342,
            poll_interval_ms: 300,
            inputs: BuildConfigInputSet::new(),
        }
    }
}

#[cfg(test)]
#[path = "tests/mod_tests.rs"]
mod tests;
