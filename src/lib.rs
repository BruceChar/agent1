//! Shared application services used directly by the native client and optional web host.
pub mod agent;
pub mod api;
pub mod directives;
pub mod domain;
pub mod dsh;
mod engines;
pub mod files;
pub mod git;
pub mod mcp;
pub mod orchestration;
pub mod scheduler;
pub mod store;
pub mod team;
#[cfg(test)]
mod tests;
pub mod wire;
pub mod workbench;
