//! wend cloud client: login, the HTTP client, and cloud-backed search, show
//! and resume (sync and offload live in `sync.rs`). Everything here runs on
//! the user's machine, so it is open source.

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use wend_core::store::{MessageRow, SearchHit, SessionRef};
use wend_core::{config, index};

/// Largest transcript accepted back from the server (zip-bomb guard).
const MAX_REHYDRATE: u64 = 1 << 30;

// ---------- credentials and HTTP ----------

#[derive(Serialize, Deserialize)]
pub(crate) struct Credentials {
    pub(crate) server: String,
    pub(crate) device_id: i64,
    pub(crate) token: String,
}

pub struct Client {
    pub(crate) server: String,
    token: String,
    /// The enrolled device, when the client came from the credentials file.
    pub(crate) device_id: Option<i64>,
    pub(crate) agent: ureq::Agent,
    /// Uploads stream up to 64 MiB; they get the server's 30-minute window.
    pub(crate) upload_agent: ureq::Agent,
    /// This machine's id ([`machine_id`]), sent on every request.
    pub(crate) machine: String,
}

/// Logged in through the credentials file, or the `WEND_TOKEN` +
/// `WEND_SERVER` pair (the same rule `Client::load` applies).
pub fn logged_in() -> bool {
    let set = |k: &str| std::env::var(k).is_ok_and(|v| !v.trim().is_empty());
    (set("WEND_TOKEN") && set("WEND_SERVER"))
        || config::credentials_path().is_ok_and(|p| p.exists())
}

/// The stored credentials, or an error telling the user to log in.
pub(crate) fn credentials() -> Result<Credentials> {
    let path = config::credentials_path()?;
    let raw = std::fs::read_to_string(&path)
        .map_err(|_| anyhow!("not logged in to wend cloud. Run `wend setup` with your invite; no account yet: {DEFAULT_SERVER}/start"))?;
    serde_json::from_str(&raw).with_context(|| format!("corrupt {}", path.display()))
}

fn agent() -> ureq::Agent {
    agent_with_timeout(Duration::from_secs(300))
}

fn upload_agent() -> ureq::Agent {
    agent_with_timeout(Duration::from_secs(30 * 60))
}

fn agent_with_timeout(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        // A token must never follow a redirect to another host.
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .into()
}

/// `https://` anywhere, plain `http://` only to this machine. Parsed, so
/// `http://localhost:80@evil.example` is seen for what it is.
fn check_server(url: &str) -> Result<String> {
    let url = url.trim().trim_end_matches('/').to_string();
    let uri: ureq::http::Uri = url
        .parse()
        .map_err(|_| anyhow!("refusing {url}: not a valid URL"))?;
    let authority = uri
        .authority()
        .ok_or_else(|| anyhow!("refusing {url}: no host"))?;
    if authority.as_str().contains('@') {
        bail!("refusing {url}: credentials in the URL");
    }
    let host = authority.host();
    let local = matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1");
    match uri.scheme_str() {
        Some("https") => Ok(url),
        Some("http") if local => Ok(url),
        _ => bail!("refusing {url}: wend cloud needs https (plain http only for localhost)"),
    }
}

/// Server and token from the environment, if any. They only work as a pair:
/// `WEND_SERVER` alone could redirect the stored token, `WEND_TOKEN` alone
/// would have no server to go to.
fn from_env(token: Option<String>, server: Option<String>) -> Result<Option<(String, String)>> {
    match (token, server) {
        (Some(token), Some(server)) => Ok(Some((server, token))),
        (None, None) => Ok(None),
        _ => bail!("WEND_TOKEN and WEND_SERVER must be set together"),
    }
}

impl Client {
    /// The logged-in client. `WEND_TOKEN` (+ optional `WEND_SERVER`) override
    /// the credentials file; `WEND_SERVER` alone is refused, so an environment
    /// variable can never send the stored token to another server.
    pub fn load() -> Result<Client> {
        let env = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        match from_env(env("WEND_TOKEN"), env("WEND_SERVER"))? {
            Some((server, token)) => Client::new(&server, token, None),
            None => Client::from_file(),
        }
    }

    /// The client from the credentials file only, ignoring the environment
    /// (background sync must never follow an inherited `WEND_SERVER`).
    pub(crate) fn from_file() -> Result<Client> {
        let c = credentials()?;
        Client::new(&c.server, c.token, Some(c.device_id))
    }

    fn new(server: &str, token: String, device_id: Option<i64>) -> Result<Client> {
        Ok(Client {
            server: check_server(server)?,
            token,
            device_id,
            agent: agent(),
            upload_agent: upload_agent(),
            machine: machine_id()?,
        })
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.server)
    }

    pub(crate) fn auth(&self) -> String {
        format!("Bearer {}", self.token)
    }

    pub(crate) fn unreachable(&self, e: ureq::Error) -> anyhow::Error {
        anyhow!("wend cloud unreachable ({}): {e}", self.server)
    }

    /// GET a JSON body; non-2xx becomes an error carrying the server message.
    pub(crate) fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T> {
        let mut req = self
            .agent
            .get(self.url(path))
            .header("Authorization", self.auth())
            .header("x-wend-machine", &self.machine);
        for (k, v) in query {
            req = req.query(*k, *v);
        }
        let resp = req.call().map_err(|e| self.unreachable(e))?;
        json_or_error(resp)
    }

    /// POST a JSON body; the reply as [`Client::get_json`].
    pub(crate) fn post_json<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<T> {
        let resp = self
            .agent
            .post(self.url(path))
            .header("Authorization", self.auth())
            .header("x-wend-machine", &self.machine)
            .send_json(body)
            .map_err(|e| self.unreachable(e))?;
        json_or_error(resp)
    }

    /// PUT a JSON body; the reply is only a status.
    pub(crate) fn put_json(&self, path: &str, body: &serde_json::Value) -> Result<()> {
        let resp = self
            .agent
            .put(self.url(path))
            .header("Authorization", self.auth())
            .header("x-wend-machine", &self.machine)
            .send_json(body)
            .map_err(|e| self.unreachable(e))?;
        json_or_error::<serde_json::Value>(resp).map(|_| ())
    }

    /// DELETE; the reply's JSON body, `Null` without one.
    pub(crate) fn delete(&self, path: &str) -> Result<serde_json::Value> {
        let resp = self
            .agent
            .delete(self.url(path))
            .header("Authorization", self.auth())
            .header("x-wend-machine", &self.machine)
            .call()
            .map_err(|e| self.unreachable(e))?;
        json_or_error(resp)
    }
}

/// Decode a 2xx JSON body, or turn the server's `{error}` into an error.
pub(crate) fn json_or_error<T: serde::de::DeserializeOwned>(
    mut resp: ureq::http::Response<ureq::Body>,
) -> Result<T> {
    let status = resp.status();
    let body: serde_json::Value = resp
        .body_mut()
        .with_config()
        .limit(64 << 20)
        .read_json()
        .unwrap_or(serde_json::Value::Null);
    if !status.is_success() {
        return Err(ServerError {
            status: status.as_u16(),
            body,
        }
        .into());
    }
    Ok(serde_json::from_value(body)?)
}

#[derive(Debug)]
pub struct ServerError {
    pub status: u16,
    pub body: serde_json::Value,
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.status {
            401 => write!(f, "wend cloud: not authorized (token revoked or invalid); run `wend login --enroll <token>`"),
            // A 404 with an error is the server's answer ("no device 9 on
            // this account"); without one, an unknown route or record.
            404 => match self.body.get("error").and_then(|e| e.as_str()) {
                Some(msg) => write!(f, "wend cloud: {msg}"),
                None => write!(f, "wend cloud: not found"),
            },
            _ => write!(
                f,
                "wend cloud: HTTP {}: {}",
                self.status,
                self.body.get("error").and_then(|e| e.as_str()).unwrap_or("no details")
            ),
        }
    }
}

impl std::error::Error for ServerError {}

/// A 404 with no `{"error"}` body is a server without the route: say so
/// instead of "not found". A 404 that names an error (a device that is not
/// yours) passes through.
pub(crate) fn unsupported(cmd: &str) -> impl Fn(anyhow::Error) -> anyhow::Error + '_ {
    move |e| match e.downcast_ref::<ServerError>() {
        Some(se) if se.status == 404 && se.body.get("error").is_none() => {
            anyhow!("this wend cloud server does not support `{cmd}` yet")
        }
        _ => e,
    }
}

/// Ask on stderr; only `y` or `yes` is a yes, anything else (Enter too) is no.
pub(crate) fn yes_no(prompt: &str) -> bool {
    matches!(ask(prompt).to_ascii_lowercase().as_str(), "y" | "yes")
}

/// One line from the person, asked on stderr. Empty when there is nobody.
pub(crate) fn ask(prompt: &str) -> String {
    eprint!("{prompt}");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).ok();
    line.trim().to_string()
}

// ---------- login / logout ----------

/// Where `wend login` goes unless `--server` names another one.
pub(crate) const DEFAULT_SERVER: &str = "https://wend.usxperiments.com";

pub fn login(
    token: Option<String>,
    server: Option<String>,
    device_name: Option<String>,
) -> Result<()> {
    let token = match token.filter(|t| !t.is_empty()) {
        Some(t) => t,
        None => match std::env::var("WEND_ENROLL_TOKEN") {
            Ok(t) if !t.is_empty() => t,
            _ => {
                if std::io::stdin().is_terminal() {
                    eprint!("enrollment token: ");
                    std::io::stderr().flush().ok();
                }
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                line.trim().to_string()
            }
        },
    };
    if token.is_empty() {
        bail!("no enrollment token given: pass --enroll <token> or set WEND_ENROLL_TOKEN");
    }
    if enroll(&token, server.as_deref(), device_name)? {
        println!("next: `wend sync --dry-run` to see what would be uploaded");
    }
    Ok(())
}

/// Turn a one-time token into this machine's login. False when the person
/// said no to the account.
pub(crate) fn enroll(
    token: &str,
    server: Option<&str>,
    device_name: Option<String>,
) -> Result<bool> {
    let server = check_server(server.unwrap_or(DEFAULT_SERVER))?;
    let device_name = device_name.unwrap_or_else(default_device_name);
    let resp = agent()
        .post(format!("{server}/v1/enroll"))
        .header("x-wend-machine", machine_id()?)
        .send_json(serde_json::json!({ "token": token, "device_name": device_name }))
        .map_err(|e| anyhow!("wend cloud unreachable ({server}): {e}"))?;
    let enrolled: Enrolled =
        json_or_error(resp).map_err(|e| match e.downcast_ref::<ServerError>() {
            // It carries no login yet, so a 401 is about the invite.
            Some(se) if se.status == 401 => {
                anyhow!("this invite was used already, is too old or is mistyped; ask for a new one, or make one in Settings on {server}")
            }
            _ => e,
        })?;
    // At a terminal, the account is confirmed before anything is written.
    let ask = |email: &str| -> bool {
        yes_no(&format!(
            "This machine will sync to {}. Continue? [y/N] ",
            crate::render::safe(email)
        ))
    };
    let terminal = std::io::stdin().is_terminal();
    finish_login(
        &server,
        &device_name,
        enrolled,
        &config::credentials_path()?,
        terminal.then_some(&ask as &dyn Fn(&str) -> bool),
    )
}

/// The enroll reply. `email` is absent on servers older than phase 5.
#[derive(Deserialize)]
pub(crate) struct Enrolled {
    device_id: i64,
    token: String,
    #[serde(default)]
    email: Option<String>,
}

/// Write the new credentials, or, when `confirm` (a terminal) says no to the
/// account, revoke the new device again and leave the existing credentials
/// file untouched. No email (an older server): no question, today's output.
pub(crate) fn finish_login(
    server: &str,
    device_name: &str,
    e: Enrolled,
    path: &Path,
    confirm: Option<&dyn Fn(&str) -> bool>,
) -> Result<bool> {
    let email = e.email.as_deref().map(crate::render::safe);
    if let (Some(email), Some(confirm)) = (&email, confirm) {
        if !confirm(email) {
            let revoked = agent()
                .post(format!("{server}/v1/logout"))
                .header("Authorization", format!("Bearer {}", e.token))
                .header("x-wend-machine", machine_id()?)
                .send_empty();
            match revoked {
                Ok(r) if r.status().is_success() || r.status() == 401 => println!(
                    "not logged in: the new device was removed again and your existing login is unchanged"
                ),
                _ => println!(
                    "not logged in, but the new device {} could not be removed: revoke it in Settings in the web app or with `wend devices revoke {}`",
                    e.device_id, e.device_id
                ),
            }
            return Ok(false);
        }
    }
    write_private(
        path,
        serde_json::to_string_pretty(&Credentials {
            server: server.to_string(),
            device_id: e.device_id,
            token: e.token,
        })?
        .as_bytes(),
    )?;
    match &email {
        Some(email) => {
            println!("logged in as {email} on {server}");
            println!("this machine is device {} ({device_name})", e.device_id);
        }
        None => println!(
            "logged in to {server} as device {} ({device_name})",
            e.device_id
        ),
    }
    Ok(true)
}

fn default_device_name() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| {
            std::process::Command::new("hostname")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "device".into())
}

/// 16 random bytes. `ponytail:` std's randomly keyed SipHash instead of a
/// CSPRNG crate; ids made from it only have to be unique, which the server
/// checks where it matters.
pub(crate) fn random_bytes() -> [u8; 16] {
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let mut b = [0u8; 16];
    for (i, chunk) in b.chunks_mut(8).enumerate() {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_usize(i);
        h.write_u128(nanos);
        h.write_u32(std::process::id());
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    b
}

/// This machine's id: 32 random lowercase hex characters, created once in
/// wend's data folder (next to the credentials) and never deleted, so it
/// survives logout and login. A folder share is bound to it.
pub(crate) fn machine_id() -> Result<String> {
    let creds = config::credentials_path()?;
    machine_id_at(&creds.parent().unwrap_or(Path::new(".")).join("machine_id"))
}

fn is_machine_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn machine_id_at(path: &Path) -> Result<String> {
    for _ in 0..20 {
        match std::fs::read_to_string(path) {
            Ok(s) if is_machine_id(s.trim()) => return Ok(s.trim().to_string()),
            // A file left empty by an older version killed mid-write: absent.
            Ok(s) if s.trim().is_empty() => {
                let _ = std::fs::remove_file(path);
            }
            Ok(_) => bail!(
                "{} is not a machine id; delete it and run wend again",
                path.display()
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        }
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        // Written whole to a temp file, then linked into place, which fails
        // if the id exists: the id file is never empty or half written, and
        // two processes starting at once agree on one id.
        let id: String = random_bytes().iter().map(|b| format!("{b:02x}")).collect();
        let tmp = dir.join(format!(".machine_id.{}.{id}", std::process::id()));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let written = opts
            .open(&tmp)
            .and_then(|mut f| f.write_all(id.as_bytes()).and_then(|_| f.sync_all()))
            .and_then(|_| std::fs::hard_link(&tmp, path));
        let _ = std::fs::remove_file(&tmp);
        match written {
            Ok(()) => return Ok(id),
            // Another process won: read its id on the next turn.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).with_context(|| format!("creating {}", path.display())),
        }
    }
    bail!("could not read {}", path.display())
}

/// Create or replace a file readable only by this user.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Revoke this machine's stored device and forget it. Only the credentials
/// file counts here (never `WEND_TOKEN`), so logout cannot revoke a
/// different device than the one it deletes.
pub fn logout() -> Result<()> {
    let path = config::credentials_path()?;
    let Ok(raw) = std::fs::read_to_string(&path) else {
        println!("not logged in");
        return Ok(());
    };
    match serde_json::from_str::<Credentials>(&raw) {
        Ok(c) => {
            let revoked = check_server(&c.server).and_then(|server| {
                agent()
                    .post(format!("{server}/v1/logout"))
                    .header("Authorization", format!("Bearer {}", c.token))
                    .header("x-wend-machine", machine_id().unwrap_or_default())
                    .send_empty()
                    .map_err(|e| anyhow!("could not reach {server}: {e}"))
            });
            match revoked {
                Ok(r) if r.status().is_success() || r.status() == 401 => {}
                Ok(r) => eprintln!("warning: the server did not revoke this device (HTTP {}); revoke it from the device list", r.status()),
                Err(e) => eprintln!("warning: {e:#}; the device token is still valid on the server, revoke it from the device list"),
            }
        }
        Err(_) => eprintln!("warning: unreadable credentials file; the device token may still be valid on the server"),
    }
    std::fs::remove_file(&path)?;
    println!("logged out");
    Ok(())
}

// ---------- cloud search / show / resume ----------

#[derive(Deserialize)]
struct Status {
    sessions: i64,
    last_sync_at: Option<i64>,
}

/// `cloud: 812 sessions (Claude Code, Codex), last sync 2h ago`
pub fn header(client: &Client) -> Result<String> {
    let s: Status = client.get_json("/v1/status", &[])?;
    let ago = match s.last_sync_at {
        Some(t) => {
            let now = std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(t);
            human_age(now - t)
        }
        None => "never".into(),
    };
    Ok(format!(
        "cloud: {} sessions (Claude Code, Codex, opencode), last sync {ago}",
        s.sessions
    ))
}

/// How long before `now` (both ms since the epoch) something was.
pub(crate) fn age(ts: Option<i64>, now: i64) -> String {
    ts.map_or("no date".into(), |t| human_age((now - t) / 1000))
}

fn human_age(secs: i64) -> String {
    match secs {
        s if s < 90 => "just now".into(),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86_400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

pub fn search(
    client: &Client,
    query: &str,
    limit: usize,
    filters: &wend_core::search::SearchFilters,
) -> Result<Vec<SearchHit>> {
    #[derive(Deserialize)]
    struct Hits {
        hits: Vec<SearchHit>,
    }
    let params = search_params(query, limit, filters);
    let q: Vec<(&str, &str)> = params.iter().map(|(k, v)| (*k, v.as_str())).collect();
    Ok(client.get_json::<Hits>("/v1/search", &q)?.hits)
}

/// The query string for `/v1/search`. The query can carry text pasted from a
/// conversation, so it is scrubbed before it leaves the machine.
pub(crate) fn search_params(
    query: &str,
    limit: usize,
    filters: &wend_core::search::SearchFilters,
) -> Vec<(&'static str, String)> {
    let mut q = vec![
        ("q", wend_core::scrub::text(query).0),
        ("limit", limit.to_string()),
    ];
    for (k, v) in [
        ("role", filters.role.clone()),
        ("source", filters.source.clone()),
        ("project", filters.project.clone()),
        ("since", filters.since_ms.map(|s| s.to_string())),
    ] {
        if let Some(v) = v {
            q.push((k, v));
        }
    }
    q
}

pub struct CloudSession {
    pub session: SessionRef,
    pub messages: Vec<MessageRow>,
    /// `{member?, session}` when the session is a fork of a teammate's.
    pub forked_from: Option<serde_json::Value>,
}

/// Fetch a session by id or prefix. An ambiguous prefix lists candidates.
pub fn session(client: &Client, id: &str) -> Result<CloudSession> {
    match client.get_json::<Shown>(&format!("/v1/sessions/{}", url_segment(id)?), &[]) {
        Ok(s) => Ok(s.into()),
        Err(e) => match e.downcast_ref::<ServerError>() {
            Some(se) if se.status == 409 => {
                eprintln!("ambiguous id '{id}' in the cloud:");
                for c in se.body["candidates"].as_array().into_iter().flatten() {
                    eprintln!(
                        "{}",
                        crate::render::safe(&format!(
                            "  {}  [{}]  {}",
                            c["session_id"].as_str().unwrap_or("?"),
                            c["source"].as_str().unwrap_or("?"),
                            c["title"].as_str().unwrap_or("")
                        ))
                    );
                }
                Err(e.context("disambiguate with a longer id prefix"))
            }
            Some(se) if se.status == 404 => {
                Err(e.context(format!("no cloud session matching '{id}'")))
            }
            _ => Err(e),
        },
    }
}

/// A `show` reply, own or team.
#[derive(Deserialize)]
pub(crate) struct Shown {
    pub(crate) session: SessionRef,
    pub(crate) messages: Vec<MessageRow>,
    #[serde(default)]
    pub(crate) forked_from: Option<serde_json::Value>,
}

impl From<Shown> for CloudSession {
    fn from(s: Shown) -> Self {
        CloudSession {
            session: s.session,
            messages: s.messages,
            forked_from: s.forked_from,
        }
    }
}

/// Refused when a fork or a partial upload would be rehydrated on a machine
/// that did not make it: its cloud copy has blanks where inherited turns were.
const FORK_ELSEWHERE: &str =
    "forks resume on the machine that made them; `wend show <id>` reads your part";

pub(crate) fn url_segment(id: &str) -> Result<&str> {
    if id.len() >= 4
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Ok(id)
    } else {
        bail!("session id must be 4+ characters of letters, digits, '-' or '_'")
    }
}

/// Resume a cloud session: if its transcript is not on this machine, download
/// it (scrubbed) into the agent's own store, then print the resume command.
pub fn resume(
    client: &Client,
    id: &str,
    cwd_override: Option<PathBuf>,
) -> Result<(SessionRef, Option<PathBuf>)> {
    let shown = session(client, id)?;
    let forked = shown.forked_from.is_some();
    let s = shown.session;
    if s.session_id.starts_with("agent-") {
        bail!(
            "{} is a subagent transcript; Claude Code resumes its parent session instead",
            s.session_id
        );
    }
    let written = match s.source.as_str() {
        "claude" => {
            let cwd = cwd_override
                .or_else(|| s.project_path.as_ref().map(PathBuf::from))
                .ok_or_else(|| anyhow!("the session has no project directory; pass --cwd <dir>"))?;
            if !cwd.is_dir() {
                bail!(
                    "project directory {} does not exist here; pass --cwd <your checkout>",
                    cwd.display()
                );
            }
            // Claude Code keys its folder on the canonical path.
            let cwd = std::fs::canonicalize(&cwd)?;
            let target = claude_target(&config::projects_dir()?, &cwd, &s.session_id)?;
            if target.exists() && crate::sync::is_offloaded(&target)? {
                bail!(
                    "{} holds only lines written after this session was offloaded; move it aside, then run resume again",
                    target.display()
                );
            }
            if target.exists() {
                None
            } else {
                let raw = own_raw(client, &s.session_id, forked)?.bytes;
                write_new(&config::projects_dir()?, &target, &raw)?;
                crate::sync::forget_offloaded(&target)?;
                Some(target)
            }
        }
        "codex" => {
            let root = config::codex_sessions_dir()?;
            let on_disk = index::discover_codex(&root)?
                .into_iter()
                .find(|p| p.to_string_lossy().contains(&s.session_id));
            if let Some(p) = &on_disk {
                if crate::sync::is_offloaded(p)? {
                    bail!(
                        "{} holds only lines written after this session was offloaded; move it aside, then run resume again",
                        p.display()
                    );
                }
            }
            if on_disk.is_some() {
                None
            } else {
                let Raw {
                    bytes: raw,
                    file_name,
                    ..
                } = own_raw(client, &s.session_id, forked)?;
                let target = codex_target(&root, &s.session_id, &raw, file_name.as_deref())?;
                write_new(&root, &target, &raw)?;
                crate::sync::forget_offloaded(&target)?;
                // Offloaded under the name Codex compressed it to.
                let mut zst = target.clone().into_os_string();
                zst.push(".zst");
                crate::sync::forget_offloaded(Path::new(&zst))?;
                Some(target)
            }
        }
        other => bail!("resuming {other} sessions from the cloud is not supported yet"),
    };
    Ok((s, written))
}

/// The own-account transcript, refused for a fork or a partial upload.
fn own_raw(client: &Client, session_id: &str, forked: bool) -> Result<Raw> {
    if forked {
        bail!("{FORK_ELSEWHERE}");
    }
    let raw = client.raw(
        &format!("/v1/sessions/{}/raw", url_segment(session_id)?),
        &[],
    )?;
    if raw.partial {
        bail!("{FORK_ELSEWHERE}");
    }
    Ok(raw)
}

/// A downloaded transcript.
pub(crate) struct Raw {
    pub(crate) bytes: Vec<u8>,
    /// The original file name (no directories) as the server recorded it.
    pub(crate) file_name: Option<String>,
    /// The upload had inherited lines blanked (`x-wend-partial: 1`).
    pub(crate) partial: bool,
}

impl Client {
    /// The scrubbed transcript at `path`, decompressed with a size cap.
    pub(crate) fn raw(&self, path: &str, query: &[(&str, &str)]) -> Result<Raw> {
        let mut req = self
            .agent
            .get(self.url(path))
            .header("Authorization", self.auth())
            .header("x-wend-machine", &self.machine);
        for (k, v) in query {
            req = req.query(*k, *v);
        }
        let mut resp = req.call().map_err(|e| self.unreachable(e))?;
        if !resp.status().is_success() {
            return Err(json_or_error::<serde_json::Value>(resp)
                .err()
                .unwrap_or_else(|| anyhow!("wend cloud: unexpected reply")));
        }
        let header = |k: &str| {
            resp.headers()
                .get(k)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let file_name = header("x-wend-file");
        let partial = header("x-wend-partial").as_deref() == Some("1");
        let compressed = resp
            .body_mut()
            .with_config()
            .limit(256 << 20)
            .read_to_vec()?;
        let mut out = Vec::new();
        zstd::stream::read::Decoder::new(&compressed[..])?
            .take(MAX_REHYDRATE + 1)
            .read_to_end(&mut out)?;
        if out.len() as u64 > MAX_REHYDRATE {
            bail!("downloaded transcript is over the 1 GB cap");
        }
        Ok(Raw {
            bytes: out,
            file_name,
            partial,
        })
    }
}

/// Claude Code's folder name for a working directory: every character that
/// is not an ASCII letter or digit becomes `-`.
pub fn encode_cwd(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

pub(crate) fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// `<projects>/<encoded cwd>/<uuid>.jsonl`, built only from local data and a
/// validated id, so the server cannot steer where the file lands.
pub fn claude_target(projects: &Path, cwd: &Path, session_id: &str) -> Result<PathBuf> {
    if !is_uuid(session_id) {
        bail!("refusing to write session '{session_id}': not a UUID");
    }
    Ok(projects
        .join(encode_cwd(cwd))
        .join(format!("{session_id}.jsonl")))
}

/// `<sessions>/YYYY/MM/DD/rollout-YYYY-MM-DDTHH-MM-SS-<uuid>.jsonl`.
/// Codex names rollouts in local time, so the original file name (from the
/// server) is used when it has exactly that shape for this session id;
/// otherwise the name is built from the rollout's own UTC timestamp.
pub fn codex_target(
    root: &Path,
    session_id: &str,
    raw: &[u8],
    file_name: Option<&str>,
) -> Result<PathBuf> {
    if !is_uuid(session_id) {
        bail!("refusing to write session '{session_id}': not a UUID");
    }
    let stamp = match file_name.and_then(|n| rollout_stamp(n, session_id)) {
        Some(s) => s,
        None => utc_stamp(raw)?,
    };
    let (y, mo, d) = (&stamp[0..4], &stamp[5..7], &stamp[8..10]);
    Ok(root
        .join(y)
        .join(mo)
        .join(d)
        .join(format!("rollout-{stamp}-{session_id}.jsonl")))
}

/// `YYYY-MM-DDTHH-MM-SS` from `rollout-<that>-<id>.jsonl` (or `.jsonl.zst`,
/// restored as plain `.jsonl`), digits checked.
fn rollout_stamp(name: &str, session_id: &str) -> Option<String> {
    let stamp = name
        .strip_suffix(".zst")
        .unwrap_or(name)
        .strip_prefix("rollout-")?
        .strip_suffix(&format!("-{session_id}.jsonl"))?;
    let ok = stamp.len() == 19
        && stamp.char_indices().all(|(i, c)| match i {
            4 | 7 | 13 | 16 => c == '-',
            10 => c == 'T',
            _ => c.is_ascii_digit(),
        });
    ok.then(|| stamp.to_string())
}

/// `YYYY-MM-DDTHH-MM-SS` from the first line's `session_meta` timestamp.
fn utc_stamp(raw: &[u8]) -> Result<String> {
    let first = raw.split(|b| *b == b'\n').next().unwrap_or_default();
    let meta: serde_json::Value = serde_json::from_slice(first).unwrap_or_default();
    let ts = meta["payload"]["timestamp"]
        .as_str()
        .or_else(|| meta["timestamp"].as_str())
        .ok_or_else(|| anyhow!("rollout has no session_meta timestamp"))?;
    // 2026-11-20T12:01:43.452Z -> 2026-11-20T12-01-43
    let stamp: String = ts
        .chars()
        .take(19)
        .map(|c| if c == ':' { '-' } else { c })
        .collect();
    rollout_stamp(&format!("rollout-{stamp}-x.jsonl"), "x")
        .ok_or_else(|| anyhow!("bad timestamp {ts:?}"))
}

/// Write a new file under `root`: the target must stay inside `root`, no
/// directory on the way may be a symlink, and an existing file is never
/// overwritten.
pub fn write_new(root: &Path, target: &Path, bytes: &[u8]) -> Result<()> {
    let rel = target
        .strip_prefix(root)
        .map_err(|_| anyhow!("refusing to write outside {}", root.display()))?;
    if rel
        .components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        bail!("refusing path {}", target.display());
    }
    std::fs::create_dir_all(root)?;
    let mut dir = root.to_path_buf();
    let parts: Vec<_> = rel.components().collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        dir.push(part);
        match std::fs::symlink_metadata(&dir) {
            Ok(m) if m.file_type().is_symlink() => {
                bail!("refusing to write through symlink {}", dir.display())
            }
            Ok(_) => {}
            Err(_) => std::fs::create_dir(&dir)?,
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(target)
        .with_context(|| format!("{} already exists or cannot be created", target.display()))?;
    if let Err(e) = f.write_all(bytes).and_then(|_| f.sync_all()) {
        // A truncated transcript would be mistaken for a complete one later.
        let _ = std::fs::remove_file(target);
        return Err(e.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One request on a local port: its request line and headers, answered
    /// with an empty 204.
    fn one_request_server() -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut head = String::new();
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                head.push_str(&line);
                line.clear();
            }
            let _ = reader
                .get_mut()
                .write_all(b"HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n");
            let _ = tx.send(head);
        });
        (url, rx)
    }

    #[test]
    fn declining_the_account_revokes_the_new_device_and_keeps_the_old_login() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credentials.json");
        std::fs::write(
            &path,
            r#"{"server":"https://old","device_id":1,"token":"old"}"#,
        )
        .unwrap();
        let (server, seen) = one_request_server();
        let enrolled = Enrolled {
            device_id: 5,
            token: "wend_dev_new".into(),
            email: Some("ada@x.io".into()),
        };
        let asked = std::cell::RefCell::new(None);
        let no = |email: &str| {
            *asked.borrow_mut() = Some(email.to_string());
            false
        };
        finish_login(&server, "laptop", enrolled, &path, Some(&no)).unwrap();
        assert_eq!(asked.borrow().as_deref(), Some("ada@x.io"));
        let head = seen.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(head.starts_with("POST /v1/logout "), "{head}");
        assert!(
            head.to_ascii_lowercase()
                .contains("authorization: bearer wend_dev_new"),
            "{head}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"server":"https://old","device_id":1,"token":"old"}"#,
            "the existing login is untouched"
        );
    }

    #[test]
    fn accepting_or_an_older_server_writes_the_login() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credentials.json");
        let yes = |_: &str| true;
        let e = Enrolled {
            device_id: 5,
            token: "t5".into(),
            email: Some("ada@x.io".into()),
        };
        finish_login("https://s", "laptop", e, &path, Some(&yes)).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("\"t5\""));
        // No email (older server): nothing is asked even at a terminal.
        let never = |_: &str| -> bool { panic!("asked without an email") };
        let e = Enrolled {
            device_id: 6,
            token: "t6".into(),
            email: None,
        };
        finish_login("https://s", "laptop", e, &path, Some(&never)).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("\"t6\""));
    }

    #[test]
    fn the_machine_id_is_made_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wend").join("machine_id");
        let first = machine_id_at(&path).unwrap();
        assert!(is_machine_id(&first), "{first}");
        assert_eq!(machine_id_at(&path).unwrap(), first);
        // Logout deletes only the credentials next to it.
        std::fs::write(dir.path().join("wend").join("credentials.json"), "{}").unwrap();
        std::fs::remove_file(dir.path().join("wend").join("credentials.json")).unwrap();
        assert_eq!(machine_id_at(&path).unwrap(), first);
        let other = machine_id_at(&dir.path().join("other")).unwrap();
        assert_ne!(other, first);
        std::fs::write(&path, "not an id").unwrap();
        assert!(machine_id_at(&path).is_err());
        // A stale empty file (an older version killed mid-write) is absent.
        std::fs::write(&path, "").unwrap();
        let fresh = machine_id_at(&path).unwrap();
        assert!(is_machine_id(&fresh));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), fresh);
        // No temp file is left behind.
        let left: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".machine_id."))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn servers_need_https_except_localhost() {
        assert!(check_server("https://cloud.example.com").is_ok());
        assert!(check_server("http://localhost:8787").is_ok());
        assert!(check_server("http://127.0.0.1:8787/").is_ok());
        assert!(check_server("http://evil.example").is_err());
        assert!(check_server("http://localhost.evil.example").is_err());
        assert!(check_server("http://localhost:80@evil.example/").is_err());
        assert!(check_server("https://user:pw@cloud.example.com").is_err());
        assert!(check_server("ftp://cloud.example.com").is_err());
    }

    #[test]
    fn cwd_encoding_matches_claude_code() {
        assert_eq!(
            encode_cwd(Path::new("/Users/us/coding/wend")),
            "-Users-us-coding-wend"
        );
        assert_eq!(
            encode_cwd(Path::new("/Users/us/Library/Application Support/qoop/qass")),
            "-Users-us-Library-Application-Support-qoop-qass"
        );
        assert_eq!(encode_cwd(Path::new("/x/.claude/a_b")), "-x--claude-a-b");
    }

    #[test]
    fn rehydrate_paths_are_built_locally_and_safely() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        let id = "7242d5ee-3e5c-43aa-89e6-ce3b2754602c";
        assert!(claude_target(&root, Path::new("/p"), "../../etc/passwd").is_err());
        assert!(claude_target(&root, Path::new("/p"), "not-a-uuid").is_err());
        let target = claude_target(&root, Path::new("/a/../b"), id).unwrap();
        assert!(target.starts_with(&root));
        write_new(&root, &target, b"{}\n").unwrap();
        assert!(
            write_new(&root, &target, b"x").is_err(),
            "must not overwrite"
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"{}\n");
        assert!(write_new(&root, &dir.path().join("elsewhere.jsonl"), b"x").is_err());

        #[cfg(unix)]
        {
            let outside = dir.path().join("outside");
            std::fs::create_dir(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, root.join("-link")).unwrap();
            let via_link = root.join("-link").join(format!("{id}.jsonl"));
            assert!(write_new(&root, &via_link, b"x").is_err());
            assert!(!outside.join(format!("{id}.jsonl")).exists());
        }
    }

    #[test]
    fn codex_target_uses_the_rollout_timestamp() {
        let id = "01a1f8d5-7e06-7112-9765-041bd071fcb4";
        let raw = br#"{"timestamp":"2026-11-20T12:01:43.613Z","type":"session_meta","payload":{"id":"x","timestamp":"2026-11-20T12:01:43.452Z"}}"#;
        let t = codex_target(Path::new("/r"), id, raw, None).unwrap();
        assert_eq!(
            t,
            Path::new("/r/2026/11/20").join(format!("rollout-2026-11-20T12-01-43-{id}.jsonl"))
        );
        let bad = br#"{"payload":{"timestamp":"20../11-20T12:01:43Z"}}"#;
        assert!(codex_target(Path::new("/r"), id, bad, None).is_err());
        // The server's file name wins when it has the exact shape (local time).
        let named = format!("rollout-2026-11-20T15-01-43-{id}.jsonl");
        assert_eq!(
            codex_target(Path::new("/r"), id, raw, Some(&named)).unwrap(),
            Path::new("/r/2026/11/20").join(&named)
        );
        // A rollout Codex compressed comes back as plain `.jsonl`, same stamp.
        let zst = format!("{named}.zst");
        assert_eq!(
            codex_target(Path::new("/r"), id, raw, Some(&zst)).unwrap(),
            Path::new("/r/2026/11/20").join(&named)
        );
        // Anything else is ignored.
        for evil in [
            format!("../../x-{id}.jsonl"),
            format!("rollout-2026-11-20T15-01-43-{id}.jsonl/../../x"),
            "rollout-2026-11-20T15-01-43-other.jsonl".to_string(),
        ] {
            assert_eq!(
                codex_target(Path::new("/r"), id, raw, Some(&evil)).unwrap(),
                t,
                "{evil}"
            );
        }
    }

    #[test]
    fn wend_server_alone_is_refused() {
        assert!(from_env(None, Some("https://evil.example".into())).is_err());
        assert_eq!(from_env(None, None).unwrap(), None);
        assert!(from_env(Some("t".into()), None).is_err());
        let (server, token) = from_env(Some("t".into()), Some("https://s".into()))
            .unwrap()
            .unwrap();
        assert_eq!((server.as_str(), token.as_str()), ("https://s", "t"));
    }

    #[cfg(unix)]
    #[test]
    fn credentials_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("wend").join("credentials.json");
        write_private(&p, b"{}").unwrap();
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn search_queries_are_scrubbed_before_they_leave() {
        let filters = wend_core::search::SearchFilters {
            project: Some("wend".into()),
            ..Default::default()
        };
        let q = search_params(
            "why ghp_aB3dE5fG7hJ9kL2mN4pQ6rS8tU0vW1xY2zA4 failed",
            5,
            &filters,
        );
        let query = &q.iter().find(|(k, _)| *k == "q").unwrap().1;
        assert!(
            !query.contains("ghp_aB3d") && query.contains("failed"),
            "{query}"
        );
        assert!(q.contains(&("project", "wend".to_string())));
    }
}
