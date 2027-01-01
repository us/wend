//! Path resolution for the index database and the Claude Code transcript dir.
//! Honors `WEND_DB` and `WEND_PROJECTS` env overrides (used by tests), and the
//! variables that move the agents' own folders.

use crate::error::{Error, Result};
use etcetera::{choose_app_strategy, AppStrategy, AppStrategyArgs};
use std::path::PathBuf;

fn app_strategy() -> Result<impl AppStrategy> {
    choose_app_strategy(AppStrategyArgs {
        top_level_domain: "com".to_string(),
        author: "wend".to_string(),
        app_name: "wend".to_string(),
    })
    .map_err(|e| Error::InvalidData(format!("cannot resolve app directories: {e}")))
}

/// Path to the index database (`…/wend/index.db`). Override with `WEND_DB`.
pub fn index_db_path() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("WEND_DB") {
        return Ok(PathBuf::from(p));
    }
    Ok(app_strategy()?.data_dir().join("index.db"))
}

/// The cloud login (`…/wend/credentials.json`, created `0600`). Override with
/// `WEND_CREDENTIALS`.
pub fn credentials_path() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("WEND_CREDENTIALS") {
        return Ok(PathBuf::from(p));
    }
    Ok(app_strategy()?.config_dir().join("credentials.json"))
}

/// Directory for cached embedding models. Override with `WEND_MODEL_CACHE`.
pub fn model_cache_dir() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("WEND_MODEL_CACHE") {
        return Ok(PathBuf::from(p));
    }
    Ok(app_strategy()?.cache_dir().join("models"))
}

/// The folder an agent keeps its files in: what its own variable says, else
/// `name` in the home folder. An empty variable counts as not set.
fn agent_dir(var: &str, name: &str) -> Result<PathBuf> {
    if let Some(p) = std::env::var_os(var).filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    let home = etcetera::home_dir()
        .map_err(|e| Error::InvalidData(format!("cannot find home dir: {e}")))?;
    Ok(home.join(name))
}

/// Directory holding Claude Code session transcripts (`~/.claude/projects`,
/// or `projects` in `CLAUDE_CONFIG_DIR`). Override with `WEND_PROJECTS`.
pub fn projects_dir() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("WEND_PROJECTS") {
        return Ok(PathBuf::from(p));
    }
    Ok(agent_dir("CLAUDE_CONFIG_DIR", ".claude")?.join("projects"))
}

/// Directory holding Codex rollout logs (`~/.codex/sessions`, or `sessions` in
/// `CODEX_HOME`, recursive). Override with `WEND_CODEX_SESSIONS`.
pub fn codex_sessions_dir() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("WEND_CODEX_SESSIONS") {
        return Ok(PathBuf::from(p));
    }
    Ok(agent_dir("CODEX_HOME", ".codex")?.join("sessions"))
}

/// Opencode's SQLite database (`~/.local/share/opencode/opencode.db`).
/// Override with `WEND_OPENCODE_DB`. `None` when the file does not exist:
/// opencode simply is not installed, which is not an error.
pub fn opencode_db_path() -> Result<Option<PathBuf>> {
    if let Ok(p) = std::env::var("WEND_OPENCODE_DB") {
        let p = PathBuf::from(p);
        return Ok(p.is_file().then_some(p));
    }
    let home = etcetera::home_dir()
        .map_err(|e| Error::InvalidData(format!("cannot find home dir: {e}")))?;
    let p = home
        .join(".local")
        .join("share")
        .join("opencode")
        .join("opencode.db");
    Ok(p.is_file().then_some(p))
}
