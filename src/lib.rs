pub mod a2a;
pub mod agent;
pub mod config;
pub mod demo;
pub mod mcp;
pub mod providers;
pub mod runtime;
pub mod store;
pub mod transport;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MAX_BYTES: usize = 2 * 1024 * 1024;

pub fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Keep line breaks, strip control codes from untrusted terminal output.
pub fn printable(value: &str) -> String {
    value
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect()
}
