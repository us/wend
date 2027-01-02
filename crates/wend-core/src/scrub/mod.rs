//! Secret scrubbing for transcripts before they leave the machine.
//!
//! Two layers:
//! - [`text`] redacts secrets in a string with the gitleaks default rules plus
//!   wend's own (see `engine.rs`), a base64-decode check and a high-entropy
//!   check. Matches become `[REDACTED:<rule>]`.
//! - [`Scrubber`] works on transcript lines (Claude Code or Codex JSONL). It
//!   drops the content of tool calls that read or write secrets files, print
//!   the environment, or ran wend itself (every copy of the result, including
//!   Claude Code's `toolUseResult`, repeated request copies and Codex exec
//!   events), replaces images, keeps signed and encrypted fields
//!   byte-identical, and redacts every other string. It never drops a line, so
//!   a scrubbed session still resumes.
//!
//! This is best-effort pattern matching. It raises the floor; it cannot
//! promise that no secret ever leaves.

mod engine;
mod policy;

pub use engine::Hit;

use regex::Regex;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// Redact secrets in plain text.
pub fn text(s: &str) -> (String, Vec<Hit>) {
    engine::Engine::get()
        .redact(s, true)
        .unwrap_or_else(|| (s.to_string(), Vec::new()))
}

/// The byte ranges [`text`] would redact in `s`, sorted; overlaps are not
/// merged. For callers that must keep positions (`wend why` drops every hunk
/// line that intersects one).
pub fn secret_ranges(s: &str) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = engine::Engine::get()
        .find(s, true)
        .into_iter()
        .map(|(start, end, _)| (start, end))
        .collect();
    ranges.sort_unstable();
    ranges
}

/// Is `path` a secrets file by name (`.env`, keys, credentials ...), the
/// path policy the transcript scrubber applies to tool calls?
pub fn is_sensitive_path(path: &str) -> bool {
    policy::is_sensitive(path)
}

/// How many rules are loaded (gitleaks + wend).
pub fn rule_count() -> usize {
    engine::Engine::get().rule_count()
}

/// Version of the scrubbing rules, sent with every upload. The server
/// re-scrubs every upload with its own (newest) rules before indexing, so it
/// does not need to branch on this yet; it is stored for later re-scrubs.
pub const RULESET_VERSION: u32 = 1;

pub const SENSITIVE_READ: &str = "[DROPPED:sensitive-read]";
pub const SENSITIVE_WRITE: &str = "[DROPPED:sensitive-write]";
pub const UNFINISHED_CALL: &str = "[DROPPED:unfinished-call]";
pub const WEND_OUTPUT: &str = "[DROPPED:wend-output]";

/// Which agent wrote the transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Claude,
    Codex,
    /// wend's opencode session export (see `index::opencode::export_sessions`).
    Opencode,
}

impl Format {
    /// The format for an upload's source name (`claude`, `codex`, `opencode`).
    /// One mapping for client and server, so both scrub alike.
    pub fn from_source(source: &str) -> Format {
        match source {
            "codex" => Format::Codex,
            "opencode" => Format::Opencode,
            _ => Format::Claude,
        }
    }
}

/// Scrubs one transcript file line by line, from its first line. Keep one per
/// file: a decision made on a tool call (sensitive, or ran wend) applies to
/// its result on a later line.
#[derive(Debug)]
pub struct Scrubber {
    format: Format,
    sensitive: HashSet<String>,
    wend: HashSet<String>,
    /// A user-typed `!command` was sensitive (or ran wend); its output
    /// arrives on a later line.
    bang: Option<&'static str>,
}

/// Input fields that carry file content in Claude Code's write tools.
const WRITE_FIELDS: &[&str] = &[
    "content",
    "new_string",
    "old_string",
    "edits",
    "new_source",
    "patchText",
];
/// Fields that carry a call's output in Codex records.
const OUTPUT_FIELDS: &[&str] = &[
    "output",
    "stdout",
    "stderr",
    "aggregated_output",
    "formatted_output",
    "chunk",
    "result",
];
/// Content fields blanked on an object that names a secrets file.
const FILE_CONTENT_FIELDS: &[&str] = &[
    "url",
    "source",
    "content",
    "text",
    "stdout",
    "stderr",
    "originalFile",
    "structuredPatch",
    "hunks",
    "snippet",
    "newString",
    "oldString",
];

/// What a tool call touches: paths and commands, never file bodies.
#[derive(Default)]
struct Targets {
    paths: Vec<String>,
    commands: Vec<String>,
}

impl Targets {
    /// Commands are judged without the bodies of their heredocs, which are
    /// content.
    fn sensitive(&self) -> bool {
        self.paths.iter().any(|p| policy::is_sensitive(p))
            || self.commands.iter().any(|c| {
                policy::is_sensitive(&without_heredocs(c))
                    || patch_paths(c).iter().any(|p| policy::is_sensitive(p))
            })
    }

    fn runs_wend(&self) -> bool {
        self.commands.iter().any(|c| policy::runs_wend(c))
    }

    /// A sensitive command that writes (redirect, heredoc, tee, sed -i) carries the
    /// secret in the command itself.
    fn writes(&self) -> bool {
        self.commands.iter().any(|c| {
            let head = without_heredocs(c)
                .replace("2>&1", "")
                .replace(">/dev/null", "")
                .replace("> /dev/null", "");
            head.contains('>')
                || c.contains("<<")
                || head.contains("tee ")
                || (head.contains("sed ") && (head.contains(" -i") || head.contains(" --in-place")))
                || {
                    let ps = head.to_ascii_lowercase();
                    ["set-content", "add-content", "out-file", "writealltext"]
                        .iter()
                        .any(|w| ps.contains(w))
                }
        })
    }

    fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.commands.is_empty()
    }
}

impl Scrubber {
    pub fn new(format: Format) -> Self {
        Scrubber {
            format,
            sensitive: HashSet::new(),
            wend: HashSet::new(),
            bang: None,
        }
    }

    /// Scrub one line. Returns the line to keep (the exact input bytes when
    /// nothing was found) and the hits. Never drops the line.
    pub fn line(&mut self, line: &str) -> (String, Vec<Hit>) {
        // As the index reads it: a call with half an emoji is still a call.
        let Ok(mut value) = crate::parser::json_line(line) else {
            return text(line);
        };
        let mut hits = Vec::new();
        let mut changed = match self.format {
            Format::Claude => self.claude(&mut value, &mut hits),
            Format::Codex => self.codex(&mut value),
            Format::Opencode => opencode(&mut value),
        };
        changed |= walk(&mut value, None, &mut hits);
        if !changed {
            return (line.to_string(), hits);
        }
        let out = serde_json::to_string(&value).unwrap_or_else(|_| text(line).0);
        (out, hits)
    }

    /// Claude Code. Tool calls, results and thinking blocks are handled
    /// wherever they appear: `api-request-blob` lines repeat earlier messages.
    fn claude(&mut self, v: &mut Value, hits: &mut Vec<Hit>) -> bool {
        let mut tool_result_tag = None;
        let mut changed = self.claude_bang(v);
        changed |= self.claude_visit(v, hits, &mut tool_result_tag);
        if let Some(tag) = tool_result_tag {
            if let Some(obj) = v.as_object_mut() {
                if obj.contains_key("toolUseResult") {
                    obj.insert("toolUseResult".into(), Value::String(tag.into()));
                }
            }
        }
        changed
    }

    /// `!command` typed by the user: `<bash-input>` on one line, its
    /// `<bash-stdout>` / `<bash-stderr>` on the next.
    fn claude_bang(&mut self, v: &mut Value) -> bool {
        let Some(content) = v.pointer_mut("/message/content") else {
            return false;
        };
        let Some(msg) = content.as_str() else {
            return false;
        };
        if let Some(rest) = msg.split("<bash-input>").nth(1) {
            let cmd = rest.split("</bash-input>").next().unwrap_or_default();
            self.bang = if policy::is_sensitive(&without_heredocs(cmd)) {
                Some(SENSITIVE_READ)
            } else if policy::runs_wend(cmd) {
                Some(WEND_OUTPUT)
            } else {
                None
            };
            return false;
        }
        if msg.contains("<bash-stdout>") || msg.contains("<bash-stderr>") {
            if let Some(tag) = self.bang.take() {
                *content = Value::String(tag.into());
                return true;
            }
        }
        false
    }

    fn claude_visit(
        &mut self,
        v: &mut Value,
        hits: &mut Vec<Hit>,
        tag: &mut Option<&'static str>,
    ) -> bool {
        match v {
            Value::Object(obj) => {
                let mut changed = false;
                match obj.get("type").and_then(Value::as_str) {
                    Some("tool_use") => changed |= self.claude_tool_use(obj),
                    Some("tool_result") => {
                        if let Some(t) =
                            self.tag_for(obj.get("tool_use_id").and_then(Value::as_str))
                        {
                            obj.insert("content".into(), Value::String(t.into()));
                            *tag = Some(t);
                            return true;
                        }
                    }
                    // The same call in a record of its own, without the type:
                    // `call-started`, and `call` of a `declined-call`.
                    _ if obj.get("name").is_some_and(Value::is_string) => {
                        changed |= self.claude_tool_use(obj)
                    }
                    _ => {}
                }
                changed |= blank_sensitive_file(obj);
                for x in obj.values_mut() {
                    changed |= self.claude_visit(x, hits, tag);
                }
                changed
            }
            Value::Array(items) => {
                let mut changed = false;
                let before = items.len();
                items.retain(|b| !dirty_thinking(b, hits));
                if items.len() != before {
                    changed = true;
                    if items.is_empty() {
                        items.push(placeholder_text("[thinking omitted]"));
                    }
                }
                for x in items.iter_mut() {
                    changed |= self.claude_visit(x, hits, tag);
                }
                changed
            }
            _ => false,
        }
    }

    fn claude_tool_use(&mut self, block: &mut Map<String, Value>) -> bool {
        let id = block
            .get("id")
            .or_else(|| block.get("toolUseId"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let is_glob = block.get("name").and_then(Value::as_str) == Some("Glob");
        let Some(Value::Object(input)) = block.get_mut("input") else {
            return false;
        };
        let mut t = Targets::default();
        call_targets(input, &mut t);
        if is_glob {
            // Glob's `pattern` is a path pattern (Grep's is a regex, not a path).
            if let Some(p) = input.get("pattern").and_then(Value::as_str) {
                t.paths.push(p.to_string());
            }
        }
        let sensitive = t.sensitive();
        if let Some(id) = id {
            if sensitive {
                self.sensitive.insert(id);
            } else if t.runs_wend() {
                self.wend.insert(id);
            }
        }
        if !sensitive {
            return false;
        }
        let mut changed = blank_fields(input, WRITE_FIELDS, SENSITIVE_WRITE);
        if t.writes() {
            changed |= blank_fields(input, &["command"], SENSITIVE_WRITE);
        }
        // Why a call was declined, which can repeat its command.
        changed |= blank_fields(block, &["message"], SENSITIVE_WRITE);
        changed
    }

    /// Codex: a call carries a `call_id` (or an item `id`) with its command,
    /// arguments, action, patch or file changes below it; outputs come back
    /// with the same id, sometimes more than once.
    fn codex(&mut self, v: &mut Value) -> bool {
        let mut changed = false;
        visit_objects(v, &mut |obj| changed |= self.codex_object(obj));
        changed
    }

    fn codex_object(&mut self, obj: &mut Map<String, Value>) -> bool {
        let Some(id) = obj
            .get("call_id")
            .or_else(|| obj.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return false;
        };
        let mut changed = false;

        let mut t = Targets::default();
        call_targets(obj, &mut t);
        if !t.is_empty() {
            if t.sensitive() {
                self.sensitive.insert(id.clone());
                changed |= blank_fields(obj, &["input", "changes"], SENSITIVE_WRITE);
                if t.writes() {
                    changed |= blank_fields(
                        obj,
                        &["command", "cmd", "arguments", "action"],
                        SENSITIVE_WRITE,
                    );
                }
            } else if t.runs_wend() {
                self.wend.insert(id.clone());
            }
        }

        if let Some(tag) = self.tag_for(Some(&id)) {
            changed |= blank_fields(obj, OUTPUT_FIELDS, tag);
        }
        changed
    }

    fn tag_for(&self, id: Option<&str>) -> Option<&'static str> {
        let id = id?;
        if self.sensitive.contains(id) {
            Some(SENSITIVE_READ)
        } else if self.wend.contains(id) {
            Some(WEND_OUTPUT)
        } else {
            None
        }
    }
}

/// opencode: a tool block carries its input and its output together
/// (`{type:"tool", state:{input, content|output, metadata, error, raw}}`), so
/// no state crosses lines. File parts naming a secrets file lose their bytes.
fn opencode(v: &mut Value) -> bool {
    let mut changed = false;
    visit_objects(v, &mut |obj| {
        changed |= opencode_tool(obj);
        changed |= blank_sensitive_file(obj);
    });
    changed
}

fn opencode_tool(obj: &mut Map<String, Value>) -> bool {
    if obj.get("type").and_then(Value::as_str) != Some("tool") {
        return false;
    }
    let Some(Value::Object(state)) = obj.get_mut("state") else {
        return false;
    };
    // A call still being written has its input as unfinished JSON text. What
    // it targets may not be there yet, and the finished call replaces it.
    let mut changed = false;
    for k in ["input", "raw"] {
        if let Some(text @ Value::String(_)) = state.get_mut(k) {
            *text = Value::String(UNFINISHED_CALL.into());
            changed = true;
        }
    }
    let mut t = Targets::default();
    if let Some(Value::Object(input)) = state.get("input") {
        call_targets(input, &mut t);
        // `execute` runs a script: its text, and the calls it made. The whole
        // text is judged, so a script that only says `item.key` is dropped
        // too: better than missing a file name.
        if let Some(Value::String(code)) = input.get("code") {
            t.paths.push(code.clone());
        }
    }
    let calls = state.get("metadata").and_then(|m| m.get("toolCalls"));
    for call in calls.and_then(Value::as_array).into_iter().flatten() {
        if let Some(Value::Object(input)) = call.get("input") {
            call_targets(input, &mut t);
        }
    }
    let sensitive = t.sensitive();
    let tag = if sensitive {
        SENSITIVE_READ
    } else if t.runs_wend() {
        WEND_OUTPUT
    } else {
        return changed;
    };
    if let Some(content) = state.get_mut("content") {
        // v2 keeps a block list, older exports a plain string.
        *content = if content.is_array() {
            serde_json::json!([{ "type": "text", "text": tag }])
        } else {
            Value::String(tag.into())
        };
        changed = true;
    }
    changed |= blank_fields(state, &["output", "metadata", "error", "raw"], tag);
    if sensitive {
        if let Some(Value::Object(input)) = state.get_mut("input") {
            changed |= blank_fields(input, WRITE_FIELDS, SENSITIVE_WRITE);
            changed |= blank_fields(input, FILE_CONTENT_FIELDS, SENSITIVE_WRITE);
            changed |= blank_fields(input, &["code"], SENSITIVE_WRITE);
            if t.writes() {
                changed |= blank_fields(input, &["command"], SENSITIVE_WRITE);
            }
        }
    }
    changed
}

/// Collect a call's paths and commands from its input or call object. Only
/// fields that name a target are read; file bodies are never classified.
fn call_targets(m: &Map<String, Value>, t: &mut Targets) {
    for (k, x) in m {
        match (k.as_str(), x) {
            // `include` is the file filter of opencode's grep, `from` the
            // file a script copies.
            (
                "file_path" | "filePath" | "path" | "notebook_path" | "glob" | "include" | "from",
                _,
            ) => push_strings(x, &mut t.paths),
            ("command" | "cmd", _) => t.commands.extend(command_text(x)),
            ("arguments", Value::String(s)) => {
                if let Ok(Value::Object(parsed)) = serde_json::from_str::<Value>(s) {
                    call_targets(&parsed, t);
                }
            }
            ("arguments" | "action" | "invocation" | "params" | "input", Value::Object(inner)) => {
                call_targets(inner, t)
            }
            // Codex code mode: the input is JavaScript that calls the tools,
            // `tools.exec_command({"cmd": "cat .env"})`.
            ("input", Value::String(s)) if m.get("name").is_some_and(|n| n == "exec") => {
                for text in string_literals(s) {
                    if text.trim_start().starts_with("*** Begin Patch") {
                        t.paths.extend(patch_paths(&text));
                    } else {
                        t.commands.push(text);
                    }
                }
            }
            // apply_patch (Codex `input`, opencode `patchText`): only the file
            // headers name targets.
            ("input" | "patchText", Value::String(s)) => t.paths.extend(patch_paths(s)),
            ("changes", Value::Object(files)) => t.paths.extend(files.keys().cloned()),
            ("changes", Value::Array(items)) => t.paths.extend(
                items
                    .iter()
                    .filter_map(|i| i.get("path").and_then(Value::as_str).map(str::to_string)),
            ),
            _ => {}
        }
    }
}

/// The quoted strings of a script. A `'` or `"` string ends at the line's end.
/// One that is never closed means that a quote was none (a comment's
/// apostrophe, `/"/g`) and the strings after it were read inside out: then each
/// part between quotes of its line, or for a backtick of the script, counts.
fn string_literals(script: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut line_start = 0;
    let mut chars = script.char_indices();
    while let Some((at, quote)) = chars.next() {
        if quote == '\n' {
            line_start = at + 1;
        }
        if !matches!(quote, '"' | '\'' | '`') {
            continue;
        }
        let mut closed = false;
        let mut end = script.len();
        while let Some((i, c)) = chars.next() {
            if c == '\\' {
                chars.next();
            } else if c == quote || (c == '\n' && quote != '`') {
                closed = c == quote;
                end = i;
                break;
            } else if c == '\n' {
                line_start = i + 1;
            }
        }
        if closed {
            out.push(unescape(&script[at + 1..end]));
        } else {
            let from = if quote == '`' { 0 } else { line_start };
            let text = unescape(&script[from..end]);
            out.extend(text.split(['"', '\'', '`']).map(str::to_string));
            line_start = end + 1;
        }
    }
    out
}

/// `\n` and escaped quotes of a script's string. Other escapes stay.
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some(c @ ('"' | '\'' | '`' | '/')) => out.push(c),
                Some(c) => out.extend(['\\', c]),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

fn push_strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| push_strings(x, out)),
        _ => {}
    }
}

/// A command as shell text. An argv like `["/bin/zsh", "-lc", "script"]` is
/// unwrapped to `script`.
fn command_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => {
            let argv: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
            if argv.len() >= 3 && policy::is_shell(argv[0]) && policy::is_c_flag(argv[1]) {
                Some(argv[2..].join(" "))
            } else {
                Some(argv.join(" "))
            }
        }
        _ => None,
    }
}

/// The command without its heredoc bodies. The rest of the line that opens one
/// still counts (`cat <<EOF > .env`), and so does all that follows the body. A
/// body that a shell runs (`bash <<EOF`) is no content and stays. What only
/// looks like a heredoc has no end (`1 << 2`), or the same one opens again
/// before it (`grep '<<EOF' x`).
fn without_heredocs(command: &str) -> String {
    let lines: Vec<&str> = command.lines().collect();
    let mut last = HashMap::new();
    for (i, l) in lines.iter().enumerate() {
        last.insert(heredoc_end(l).0, i);
    }
    let mut out = String::new();
    let mut i = 0;
    while i < lines.len() {
        out.push_str(lines[i]);
        out.push('\n');
        let tag = heredoc_tag(lines[i]).filter(|t| last.get(t).is_some_and(|end| *end > i));
        i += 1;
        let Some(tag) = tag else { continue };
        let stop = (i..lines.len())
            .find(|j| heredoc_end(lines[*j]).0 == tag || heredoc_tag(lines[*j]) == Some(tag));
        if let Some(end) = stop.filter(|j| heredoc_end(lines[*j]).0 == tag) {
            out.push_str(heredoc_end(lines[end]).1);
            out.push('\n');
            i = end + 1;
        }
    }
    out
}

/// The word that may end a heredoc on this line, and what follows it when the
/// heredoc stands in a quoted script: `EOF' && ls`.
fn heredoc_end(line: &str) -> (&str, &str) {
    let line = line.trim();
    let at = line.find(['\'', '"', ')']).unwrap_or(line.len());
    (line[..at].trim_end(), &line[at..])
}

/// The word that ends the heredoc `line` opens, unless a shell runs its body.
fn heredoc_tag(line: &str) -> Option<&str> {
    static SHELL: OnceLock<Regex> = OnceLock::new();
    let at = line
        .match_indices("<<")
        .map(|(i, _)| i)
        .find(|i| !line[i + 2..].starts_with('<') && !line[..*i].ends_with('<'))?;
    let shell = SHELL.get_or_init(|| {
        Regex::new(r#"(?:^|[\s;&|(/'"])(?:bash|sh|zsh|dash|ksh|ssh)(?:\s[^'"|;&>]*)?['"]?\s*$"#)
            .expect("shell pattern must compile")
    });
    if shell.is_match(&line[..at]) {
        return None;
    }
    let rest = &line[at + 2..];
    let rest = rest.strip_prefix('-').unwrap_or(rest).trim_start();
    let tag = match rest.chars().next()? {
        q @ ('\'' | '"') => rest[1..].split(q).next()?,
        _ => rest
            .trim_start_matches('\\')
            .split(|c: char| c.is_whitespace() || ";&|<>()'\"`".contains(c))
            .next()?,
    };
    Some(tag).filter(|t| !t.is_empty())
}

fn patch_paths(patch: &str) -> Vec<String> {
    const HEADERS: [&str; 4] = [
        "*** Add File: ",
        "*** Update File: ",
        "*** Delete File: ",
        "*** Move to: ",
    ];
    patch
        .lines()
        .filter_map(|l| HEADERS.iter().find_map(|h| l.strip_prefix(h)))
        .map(|p| p.trim().to_string())
        .collect()
}

/// A thinking block whose text holds a secret. Signed, so it cannot be
/// edited; it is removed whole.
fn dirty_thinking(block: &Value, hits: &mut Vec<Hit>) -> bool {
    if block.get("type").and_then(Value::as_str) != Some("thinking") {
        return false;
    }
    let thinking = block
        .get("thinking")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (_, found) = text(thinking);
    if found.is_empty() {
        return false;
    }
    hits.extend(found);
    true
}

/// An object that names a secrets file (an @-mentioned `.env`, a hook or
/// tool payload) loses its content fields.
fn blank_sensitive_file(obj: &mut Map<String, Value>) -> bool {
    let nested = obj
        .get("source")
        .and_then(|s| s.get("path"))
        .and_then(Value::as_str);
    let names_secret_file = ["filePath", "file_path", "path", "filename"]
        .iter()
        .filter_map(|k| obj.get(*k).and_then(Value::as_str))
        .chain(nested)
        .any(policy::is_sensitive);
    names_secret_file && blank_fields(obj, FILE_CONTENT_FIELDS, SENSITIVE_READ)
}

/// Redact every string leaf except opaque ones (signatures, encrypted content,
/// image and redacted-thinking data), and replace images wherever they are.
/// A key that names a secret redacts its value outright.
fn walk(v: &mut Value, key: Option<&str>, hits: &mut Vec<Hit>) -> bool {
    match v {
        Value::String(s) => {
            // Inline binaries (Claude Code keeps read images as `base64`).
            if key == Some("base64") && s.len() > 100 {
                *s = "[binary omitted]".into();
                return true;
            }
            if key.is_some_and(is_secret_key) && looks_like_value(s) {
                hits.push(Hit {
                    rule: "secret-key-field".into(),
                    masked: engine::mask(s),
                });
                *s = "[REDACTED:secret-key-field]".into();
                return true;
            }
            // Identifier and hash fields skip the entropy checks (named rules
            // still run on them).
            let deep = !key.is_some_and(is_id_key);
            match engine::Engine::get().redact(s, deep) {
                Some((out, found)) => {
                    hits.extend(found);
                    *s = out;
                    true
                }
                None => false,
            }
        }
        Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= walk(item, key, hits);
            }
            changed
        }
        Value::Object(map) => {
            let kind = map.get("type").and_then(Value::as_str).map(str::to_string);
            match kind.as_deref() {
                Some("image") => {
                    *v = placeholder_text("[image omitted]");
                    return true;
                }
                Some("input_image") if map.contains_key("image_url") => {
                    map.insert("image_url".into(), Value::String("[image omitted]".into()));
                    return true;
                }
                _ => {}
            }
            let mut changed = false;
            for (k, item) in map.iter_mut() {
                if is_opaque(kind.as_deref(), k) {
                    continue;
                }
                changed |= walk(item, Some(k), hits);
            }
            changed
        }
        _ => false,
    }
}

fn is_opaque(kind: Option<&str>, key: &str) -> bool {
    match key {
        "encrypted_content" => true,
        "signature" => kind == Some("thinking"),
        "data" => matches!(kind, Some("base64" | "redacted_thinking")),
        _ => false,
    }
}

fn is_id_key(key: &str) -> bool {
    let words = key_words(key);
    words.last().is_some_and(|w| {
        matches!(
            w.as_str(),
            "id" | "uuid" | "hash" | "digest" | "integrity" | "etag" | "checksum" | "sha"
        )
    })
}

/// A key whose last word names a secret: `api_key`, `clientSecret`,
/// `auth_token`, `password`. `tokenizer`, `secretName` and `password_policy`
/// name something else.
fn is_secret_key(key: &str) -> bool {
    let words = key_words(key);
    let Some(last) = words.last() else {
        return false;
    };
    let prev = words.len().checked_sub(2).map(|i| words[i].as_str());
    matches!(
        last.as_str(),
        "secret"
            | "token"
            | "password"
            | "passwd"
            | "pwd"
            | "credential"
            | "credentials"
            | "apikey"
            | "auth"
            | "authorization"
    ) || (last == "key"
        && matches!(
            prev,
            Some("api" | "private" | "secret" | "access" | "signing" | "encryption")
        ))
}

/// Split a key into lowercase words on `_`, `-`, `.` and camelCase.
fn key_words(key: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in key.chars() {
        if matches!(c, '_' | '-' | '.' | ' ') {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && prev_lower {
            words.push(std::mem::take(&mut cur));
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// A value worth redacting under a secret-named key: 6+ non-space
/// characters, not a placeholder, not a URL.
fn looks_like_value(s: &str) -> bool {
    let t = s.trim();
    t.len() >= 6
        && !t.contains(char::is_whitespace)
        && !engine::is_placeholder(t.as_bytes())
        && !t.starts_with("http")
}

fn placeholder_text(t: &str) -> Value {
    serde_json::json!({ "type": "text", "text": t })
}

fn blank_fields(obj: &mut Map<String, Value>, fields: &[&str], tag: &str) -> bool {
    let mut changed = false;
    for f in fields {
        if let Some(slot) = obj.get_mut(*f) {
            // Already dropped (by this or another rule): leave it.
            if slot.as_str().is_some_and(|v| v.starts_with("[DROPPED:")) {
                continue;
            }
            // Claude Code goes through these lists when it shows the session.
            let blank = if matches!(*f, "hunks" | "structuredPatch") {
                Value::Array(Vec::new())
            } else {
                Value::String(tag.into())
            };
            if *slot != blank {
                *slot = blank;
                changed = true;
            }
        }
    }
    changed
}

fn visit_objects(v: &mut Value, f: &mut dyn FnMut(&mut Map<String, Value>)) {
    match v {
        Value::Object(m) => {
            f(m);
            for x in m.values_mut() {
                visit_objects(x, f);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| visit_objects(x, f)),
        _ => {}
    }
}

#[cfg(test)]
mod tests;
