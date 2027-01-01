//! One session on its own, for `wend share <session>`: found on this machine,
//! scrubbed and uploaded because a person asked for exactly this one. The
//! consent for whole sources is neither needed nor touched.

use std::io::BufReader;
use std::time::Duration;

use wend_core::model::Block;
use wend_core::parser::{codex::parse_codex_reader, parse_reader};
use wend_core::store::FileStat;

use super::*;

/// The server's limit for a shared session's name.
const MAX_NAME: usize = 200;
/// How long to wait for the cloud to index an upload.
const READY_SECS: u64 = 30;

/// One session, ready to upload, or already in the cloud and only there.
pub(crate) struct One {
    pub(crate) source: &'static str,
    pub(crate) session_id: String,
    /// Read from the scrubbed transcript: a title can hold a secret too.
    pub(crate) name: String,
    pub(crate) messages: usize,
    /// Removed secrets, per rule.
    pub(crate) removed: BTreeMap<String, usize>,
    /// Dropped tool outputs, images and binaries.
    pub(crate) dropped: usize,
    /// Lines left out because a fork inherited them from a teammate.
    pub(crate) blanked: usize,
    /// This device syncs the source, so later messages follow by themselves.
    pub(crate) synced: bool,
    /// The cloud's row for this transcript, when it has one.
    known: Option<ManifestFile>,
    /// `None`: this machine holds no full copy, the cloud's one is shared.
    upload: Option<Prepared>,
}

impl One {
    /// This machine has no full copy: the cloud's one is shared as it is.
    pub(crate) fn is_cloud_copy(&self) -> bool {
        self.upload.is_none()
    }
}

/// What became of an upload within [`READY_SECS`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ready {
    Yes,
    Failed,
    NotYet,
}

fn kind_of(source: &str) -> Kind {
    match source {
        "codex" => Kind::Codex,
        "opencode" => Kind::Opencode,
        _ => Kind::Claude,
    }
}

/// Is `path` (from any machine) the transcript of session `id` itself? A
/// Codex subagent's rollout carries its parent's session id inside but its
/// own id in its name, so the name decides.
fn is_transcript_of(kind: Kind, path: &str, id: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match kind {
        Kind::Opencode => path == index::opencode::opencode_file_path(id),
        Kind::Codex => {
            let name = name.strip_suffix(".zst").unwrap_or(name);
            name.strip_suffix(".jsonl")
                .and_then(|n| n.strip_suffix(id))
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('-'))
        }
        _ => name.strip_suffix(".jsonl") == Some(id),
    }
}

/// The session's transcript on this machine.
fn local(kind: Kind, id: &str) -> Result<Option<Candidate>> {
    if kind == Kind::Opencode {
        let Some(db) = config::opencode_db_path()? else {
            return Ok(None);
        };
        let exports = index::opencode::export_sessions(&db, &|i, _, _| i == id)?;
        return Ok(exports.into_iter().next().map(opencode_candidate));
    }
    let paths = match kind {
        Kind::Codex => index::discover_codex(&config::codex_sessions_dir()?)?,
        _ => index::discover_top_level(&config::projects_dir()?)?,
    };
    let mut found = Vec::new();
    file_candidates(
        paths
            .into_iter()
            .filter(|p| is_transcript_of(kind, &p.to_string_lossy(), id))
            .collect(),
        kind,
        &mut found,
    );
    // The same session under two project folders: the one written last.
    Ok(found.into_iter().max_by_key(|c| c.mtime))
}

/// What a person counts as a message: words of theirs or the agent's, not
/// tool calls, results or text the harness adds.
fn spoken(role: Option<&str>, is_meta: bool, blocks: &[Block]) -> bool {
    matches!(role, Some("user" | "assistant"))
        && !is_meta
        && blocks
            .iter()
            .any(|b| matches!(b, Block::Text { text } if !text.trim().is_empty()))
}

/// Name and message count, read from the scrubbed transcript as the cloud
/// will read it.
fn describe(p: &Prepared) -> Result<(String, usize)> {
    let text = zstd::decode_all(&p.compressed[..])?;
    let key = p.candidate.key.clone();
    let stat = FileStat {
        mtime_ns: p.candidate.mtime,
        size: p.candidate.size,
    };
    let reader = BufReader::new(&text[..]);
    let s = match p.candidate.kind {
        Kind::Opencode => index::opencode::parse_export(&text)?,
        Kind::Codex => index::assemble_codex(parse_codex_reader(reader), key, stat, None),
        _ => index::assemble(parse_reader(reader), key, String::new(), stat, None),
    };
    let messages = s
        .messages
        .iter()
        .filter(|m| spoken(m.role.as_deref(), m.is_meta, &m.blocks))
        .count();
    Ok((s.title, messages))
}

/// A share name: one line, printable, at most [`MAX_NAME`] characters.
fn one_name(title: &str) -> String {
    let line = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = line
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect();
    let name = name.trim();
    if name.is_empty() {
        "Untitled session".into()
    } else {
        name.into()
    }
}

/// Find and prepare one session. Nothing is uploaded, and with `dry_run`
/// nothing is written on this machine either.
pub(crate) fn find(client: &Client, source: &str, id: &str, dry_run: bool) -> Result<One> {
    let kind = kind_of(source);
    let manifest: Manifest = client.get_json("/v1/manifest", &[("peek", "1")])?;
    let offloaded = offloaded_paths(&state_path("offloaded.jsonl")?)?;
    let synced = load_consent(client).sources.contains(kind.name());
    // Written to again after offload, the local file is only a fragment.
    let here = local(kind, id)?.filter(|c| !offloaded.contains(&c.key));
    let Some(c) = here else {
        let known = manifest
            .files
            .iter()
            .find(|f| is_transcript_of(kind, &f.original_path, id));
        let Some(known) = known else {
            bail!("no full copy of session {id} on this machine or in your cloud account");
        };
        let cloud = crate::cloud::session(client, id)?;
        return Ok(One {
            source: kind.source(),
            session_id: id.to_string(),
            name: one_name(&cloud.session.title),
            messages: cloud
                .messages
                .iter()
                .filter(|m| {
                    let blocks: Vec<Block> =
                        serde_json::from_str(&m.content_json).unwrap_or_default();
                    spoken(m.role.as_deref(), m.is_meta, &blocks)
                })
                .count(),
            removed: BTreeMap::new(),
            dropped: 0,
            blanked: 0,
            synced,
            known: Some(known.clone()),
            upload: None,
        });
    };
    if manifest.tombstones.contains(&c.key) {
        bail!("you deleted this session from wend cloud, so it is not uploaded again");
    }
    if c.size > MAX_TRANSCRIPT {
        bail!("this session is too large for wend cloud");
    }
    let known = known_files(&manifest).get(c.key.as_str()).cloned().cloned();
    let p = prepare(c, &load_inherited(&manifest, dry_run)?)?;
    if p.compressed.len() > MAX_UPLOAD || p.raw_len as i64 > MAX_TRANSCRIPT {
        bail!("this session is too large for wend cloud");
    }
    let (title, messages) = describe(&p)?;
    if messages == 0 {
        bail!("this session has no messages yet");
    }
    Ok(One {
        source: kind.source(),
        session_id: id.to_string(),
        name: one_name(&title),
        messages,
        removed: p.hits.iter().map(|(r, m)| (r.clone(), m.len())).collect(),
        dropped: p.dropped,
        blanked: p.blanked,
        synced,
        known,
        upload: Some(p),
    })
}

/// Upload the session unless the cloud already holds these very bytes. Any
/// refusal is an error: a share must never point at something else.
pub(crate) fn upload(client: &Client, one: &One) -> Result<()> {
    let Some(p) = &one.upload else {
        return Ok(());
    };
    let key = &p.candidate.key;
    if let Some(k) = one.known.as_ref().filter(|k| k.received_hash == p.hash) {
        match client.patch_stat(key, p, k.cwd_missing) {
            Ok(()) => return Ok(()),
            // Hash no longer stored (replaced or deleted): upload it.
            Err(e) if server_status(&e) == Some(409) => {}
            Err(e) => return Err(e),
        }
    }
    client.upload(key, p).map_err(|e| match server_status(&e) {
        Some(409) => e.context("wend cloud did not take this session"),
        Some(413) => anyhow::anyhow!("this session is too large for wend cloud"),
        _ => e,
    })
}

/// Wait until the cloud has indexed exactly what was uploaded. An older
/// version of the session stays readable meanwhile, so reading it back would
/// prove nothing: the hash does.
pub(crate) fn wait_ready(client: &Client, one: &One) -> Ready {
    let (key, hash) = match (&one.upload, &one.known) {
        (Some(p), _) => (p.candidate.key.as_str(), p.hash.as_str()),
        (None, Some(k)) => (k.original_path.as_str(), k.received_hash.as_str()),
        (None, None) => return Ready::NotYet,
    };
    let start = Instant::now();
    let mut pause = Duration::from_millis(300);
    loop {
        let state = client
            .get_json::<Manifest>("/v1/manifest", &[("peek", "1")])
            .ok()
            .and_then(|m| {
                m.files
                    .into_iter()
                    .find(|f| f.original_path == key && f.received_hash == hash)
            })
            .map(|f| f.parse_state);
        match state.as_deref() {
            Some("done") => return Ready::Yes,
            Some("failed") => return Ready::Failed,
            _ if start.elapsed().as_secs() >= READY_SECS => return Ready::NotYet,
            _ => std::thread::sleep(pause),
        }
        pause = (pause * 2).min(Duration::from_secs(4));
    }
}

/// The session and team a hook preview was shown for, and when.
#[derive(Serialize, Deserialize)]
struct Previewed {
    session: String,
    team: String,
    at: i64,
}

/// A `yes` counts this long after its preview.
const PREVIEW_SECS: i64 = 30 * 60;

fn preview_path() -> Result<PathBuf> {
    state_path("share-preview.json")
}

pub(crate) fn remember_preview(session: &str, team: &str) -> Result<()> {
    let p = Previewed {
        session: session.into(),
        team: team.into(),
        at: unix_secs(),
    };
    write_private(&preview_path()?, serde_json::to_string(&p)?.as_bytes())
}

/// The team whose preview of `session` was shown lately. Used up by reading.
pub(crate) fn take_preview(session: &str) -> Result<Option<String>> {
    let path = preview_path()?;
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Ok(None);
    };
    std::fs::remove_file(&path)?;
    Ok(serde_json::from_str::<Previewed>(&raw)
        .ok()
        .filter(|p| p.session == session && (0..=PREVIEW_SECS).contains(&(unix_secs() - p.at)))
        .map(|p| p.team))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_sessions_own_transcript_matches_its_id() {
        let id = "0199f0aa-1111-7222-8333-444455556666";
        let yes = |k, p: &str| assert!(is_transcript_of(k, p, id), "{p}");
        let no = |k, p: &str| assert!(!is_transcript_of(k, p, id), "{p}");
        yes(Kind::Claude, &format!("/h/.claude/projects/-p/{id}.jsonl"));
        yes(Kind::Claude, &format!(r"C:\Users\b\projects\-p\{id}.jsonl"));
        no(Kind::Claude, &format!("/h/-p/{id}/subagents/agent-1.jsonl"));
        no(Kind::Claude, &format!("/h/-p/x{id}.jsonl"));
        let rollout = format!("/h/2026/12/27/rollout-2026-12-27T10-00-00-{id}.jsonl");
        yes(Kind::Codex, &rollout);
        yes(Kind::Codex, &format!("{rollout}.zst"));
        no(
            Kind::Codex,
            "/h/rollout-2026-12-27T10-00-00-0199f0aa-9999-7222-8333-444455556666.jsonl",
        );
        yes(Kind::Opencode, &index::opencode::opencode_file_path(id));
        no(Kind::Opencode, id);
    }

    #[test]
    fn a_share_name_is_one_printable_line() {
        assert_eq!(
            one_name("  fix\n the \u{1b}[31mlogin "),
            "fix the [31mlogin"
        );
        assert_eq!(one_name("\n\t "), "Untitled session");
        assert_eq!(one_name(&"é".repeat(300)).chars().count(), 200);
    }
}
