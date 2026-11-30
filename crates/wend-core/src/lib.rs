//! `wend-core` — the pure engine behind wend.
//!
//! Parses agent `.jsonl` transcripts (Claude Code, Codex) and the opencode
//! SQLite database, indexes them, and serves search, compaction-recovery, and
//! worktree/subagent topology. This crate is UI-free
//! and never writes to stdout — that is the CLI's job.

pub mod config;
#[cfg(any(feature = "semantic", feature = "azure"))]
pub mod embed;
pub mod error;
pub mod index;
pub mod live;
pub mod model;
pub mod parser;
pub mod paths;
pub mod recall;
pub mod recap;
pub mod recover;
pub mod remote;
pub mod scrub;
pub mod search;
pub mod store;
pub mod topology;
pub mod why;

pub use error::{Error, Result};

/// Crate version, surfaced by the CLI's `doctor` command.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_populated() {
        assert!(!VERSION.is_empty());
    }
}
