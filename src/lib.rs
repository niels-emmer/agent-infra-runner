//! runner — sandbox executor for agents.
//!
//! Run one command in a clean, disposable container and return exit code, stdout and
//! stderr. The container spec is built by a pure function from validated inputs; the
//! runner never forwards caller-supplied Docker JSON.

pub mod app;
pub mod config;
pub mod docker;
pub mod server;
pub mod spec;
pub mod store;
pub mod tar;
pub mod validate;
