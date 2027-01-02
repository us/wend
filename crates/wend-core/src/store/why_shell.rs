//! Lines a shell command wrote, for `why`: read from the text of `Bash` calls,
//! so a guess, never a proof.

use std::collections::HashSet;

use rusqlite::params;
use serde_json::Value;

use super::why::blocks;
use super::Store;
use crate::error::Result;
use crate::model::Block;
use crate::why::{root_contains, WhyHit, WhyQuery};

/// What a lookup on this machine reads besides the query: the text itself. It
/// is never sent, so it is no part of [`WhyQuery`].
pub struct LocalText<'a> {
    /// The file's repository-relative path.
    pub path: &'a str,
    /// The blamed line.
    pub line: &'a str,
    /// The lines of its hunk that were hashed.
    pub hunk: Vec<&'a str>,
    /// How many of them a command must hold.
    pub need: usize,
}

impl LocalText<'_> {
    pub(super) fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(self.path)
    }
}

/// Is this folder in the asking repository? `None` when it is gone.
pub type FolderInRepo<'a> = dyn Fn(&str) -> Option<bool> + Sync + 'a;

/// A command that wrote the line.
pub(super) struct Written {
    /// The file as the command names it.
    file: String,
    /// The absolute path that name most likely means.
    path: String,
    /// How many lines of the hunk the command holds.
    matched: usize,
}

/// One message with `Bash` calls that may have written the line.
pub(super) struct Call<'a> {
    pub(super) line_no: i64,
    pub(super) ts: Option<i64>,
    pub(super) cwd: Option<&'a str>,
    /// The folder the session was started in.
    pub(super) project: Option<&'a str>,
}

/// Candidate messages read from the index, at most.
const MAX_CALLS: usize = 500;

impl Store {
    /// Sessions in the index with a command that wrote `text.line`: the nearest
    /// before the commit of each, at most `q.limit`. The index holds commands
    /// whole, so this outlives the transcripts.
    pub fn why_commands(
        &self,
        text: &LocalText,
        q: &WhyQuery,
        folder_in_repo: &FolderInRepo,
    ) -> Result<Vec<WhyHit>> {
        // The tokenizer drops quotes and backslashes, so this also finds a line
        // that is escaped inside a script. Only `\n` and `\t` right before it
        // leave a letter at its first word.
        let phrase = |s: &str| format!("\"{}\"", s.replace(['"', '\0'], " "));
        let line = text.line.trim();
        let wanted = format!(
            "{} AND ({} OR {} OR {})",
            phrase(text.name()),
            phrase(line),
            phrase(&format!("n{line}")),
            phrase(&format!("t{line}")),
        );
        let mut stmt = self.conn.prepare(
            "SELECT m.session_fk, m.line_no, m.ts, m.cwd, m.content_json, s.session_id,
                    COALESCE(s.title,''), COALESCE(s.project_name,''), s.project_path,
                    COALESCE(s.file_path,''), s.last_ts
             FROM messages_fts
             JOIN messages m ON m.id = messages_fts.rowid
             JOIN sessions s ON s.id = m.session_fk
             WHERE messages_fts MATCH ?1 AND m.role='assistant'
               AND COALESCE(s.source_kind,'claude')='claude' AND m.ts<?2
             ORDER BY m.ts DESC LIMIT ?3",
        )?;
        let mut rows = stmt.query(params![wanted, end_of(q), MAX_CALLS as i64])?;
        let (mut seen, mut hits) = (HashSet::new(), Vec::new());
        while let Some(r) = rows.next()? {
            let pk: i64 = r.get(0)?;
            if seen.contains(&pk) {
                continue;
            }
            let (cwd, project): (Option<String>, Option<String>) = (r.get(3)?, r.get(8)?);
            let call = Call {
                line_no: r.get(1)?,
                ts: r.get(2)?,
                cwd: cwd.as_deref(),
                project: project.as_deref(),
            };
            let Some(mut hit) = blocks(&r.get::<_, String>(4)?)
                .iter()
                .find_map(|b| command_hit(b, &call, text, q, folder_in_repo))
            else {
                continue;
            };
            if !self.succeeded(pk, call.line_no, &hit.1)? {
                continue;
            }
            seen.insert(pk);
            hit.0.session_id = r.get(5)?;
            hit.0.title = r.get(6)?;
            hit.0.project = r.get(7)?;
            hit.0.project_path = project.clone();
            hit.0.file_path = r.get(9)?;
            hit.0.last_ts = r.get(10)?;
            self.fill_passage(pk, &mut hit.0)?;
            hits.push(hit.0);
            if hits.len() == q.limit {
                break;
            }
        }
        Ok(hits)
    }

    /// Did the call `id` of message `line_no` end without an error?
    fn succeeded(&self, session_fk: i64, line_no: i64, id: &str) -> Result<bool> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT content_json FROM messages
             WHERE session_fk=?1 AND line_no>?2 AND role='user' ORDER BY line_no",
        )?;
        let mut rows = stmt.query(params![session_fk, line_no])?;
        while let Some(r) = rows.next()? {
            let content: String = r.get(0)?;
            if !content.contains(id) {
                continue;
            }
            if let Some(ok) = blocks(&content).iter().find_map(|b| result_of(b, id)) {
                return Ok(ok);
            }
        }
        Ok(false)
    }
}

/// The first moment after the commit: git keeps whole seconds, and one command
/// often writes the file and commits it.
fn end_of(q: &WhyQuery) -> i64 {
    q.commit_time.map_or(i64::MAX, |c| c + 1000)
}

/// Whether the call `id` succeeded, when `b` is its result.
pub(super) fn result_of(b: &Block, id: &str) -> Option<bool> {
    match b {
        Block::ToolResult {
            tool_use_id: Some(of),
            is_error,
            ..
        } if of == id => Some(!is_error),
        _ => None,
    }
}

/// The hit of a `Bash` call that wrote the line in time and not in another
/// repository, and the call's id. Its session, its passage and whether the
/// call succeeded are the caller's.
pub(super) fn command_hit(
    b: &Block,
    call: &Call,
    text: &LocalText,
    q: &WhyQuery,
    folder_in_repo: &FolderInRepo,
) -> Option<(WhyHit, String)> {
    let Block::ToolUse { id, name, input } = b else {
        return None;
    };
    let ts = call.ts.filter(|t| *t < end_of(q))?;
    if name != "Bash" {
        return None;
    }
    let command = input.get("command").and_then(Value::as_str)?;
    let w = written_by(command, call.cwd.unwrap_or(""), text)?;
    let folder = w.path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let qualified = match folder_in_repo(folder) {
        Some(here) => here.then_some(true)?,
        None if w.path.contains('$') => false,
        // Gone by now: as for an edit, the checkout's root or the session's own
        // folder speaks for it.
        None => {
            q.root_hash.is_some_and(|h| root_contains(&w.path, h))
                || [call.cwd, call.project]
                    .into_iter()
                    .flatten()
                    .any(|f| folder_in_repo(f) == Some(true))
        }
    };
    let hit = WhyHit {
        session_id: String::new(),
        source: "claude".into(),
        title: String::new(),
        project: String::new(),
        project_path: None,
        file_path: String::new(),
        last_ts: None,
        target: true,
        qualified,
        before_commit: true,
        distance_ms: q.commit_time.map(|c| (ts - c).abs()),
        matched: w.matched,
        line_no: call.line_no,
        ts: Some(ts),
        file: w.file,
        also: Vec::new(),
        ask: None,
        ask_line: None,
        context: None,
        before: String::new(),
    };
    Some((hit, id.clone()))
}

/// What `command`, run in `cwd`, says it did to the file, when it writes the
/// line and enough of its hunk.
fn written_by(command: &str, cwd: &str, text: &LocalText) -> Option<Written> {
    let (at, file) = named(command, text.path)?;
    let parts = written_parts(command, text.name());
    let holds = |line: &str| parts.iter().any(|p| holds_line(p, line.trim()));
    if !holds(text.line) {
        return None;
    }
    let matched = text
        .hunk
        .iter()
        .map(|l| l.trim())
        .collect::<HashSet<_>>()
        .into_iter()
        .filter(|l| holds(l))
        .count();
    if matched < text.need {
        return None;
    }
    let path = if let Some(path) = in_home(&file) {
        path
    } else if is_absolute(&file) {
        file.replace('\\', "/")
    } else {
        let folder = folder_of(&command[..at], cwd);
        format!("{}/{file}", folder.trim_end_matches('/'))
    };
    Some(Written {
        file,
        path,
        matched,
    })
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || path.get(1..3).is_some_and(|d| d == ":\\" || d == ":/")
}

/// `~/x` with the home folder written out.
fn in_home(path: &str) -> Option<String> {
    let rest = path.strip_prefix('~')?.replace('\\', "/");
    let home = etcetera::home_dir().ok()?;
    Some(format!("{}{rest}", home.to_string_lossy()))
}

/// The folder a command started in `cwd` has changed to at its end.
fn folder_of(command: &str, cwd: &str) -> String {
    let mut folder = cwd.replace('\\', "/");
    for (at, _) in command.match_indices("cd ") {
        let before = command[..at].trim_end_matches(' ');
        if !before.is_empty() && !before.ends_with(['\n', ';', '(', '&']) {
            continue;
        }
        let to = word(command[at + 3..].trim_start()).replace('\\', "/");
        folder = match in_home(&to) {
            Some(path) => path,
            None if is_absolute(&to) => to,
            None => format!("{folder}/{to}"),
        };
    }
    folder
}

/// The shell word `s` begins with, without its quotes.
fn word(s: &str) -> &str {
    match s.chars().next() {
        Some(q @ ('"' | '\'')) => s[1..].split(q).next().unwrap_or(""),
        _ => s
            .split([' ', '\n', ';', '&', ')', '|'])
            .next()
            .unwrap_or(""),
    }
}

/// Where and how `command` names the file at the repository-relative `path`: an
/// absolute name, else the first one. A name whose folders are another file's
/// (`b/mod.rs` for `a/mod.rs`) is not it.
fn named(command: &str, path: &str) -> Option<(usize, String)> {
    let name = path.rsplit('/').next()?;
    let mut first = None;
    for (at, _) in command.match_indices(name) {
        let end = at + name.len();
        let mut after = command[end..].chars();
        let goes_on = match after.next() {
            Some('.') => after.next().is_some_and(char::is_alphanumeric),
            Some(c) => c.is_alphanumeric() || c == '_' || c == '-',
            None => false,
        };
        let from = command[..at]
            .rfind(|c: char| c.is_whitespace() || "\"'`=(),;:<>|&".contains(c))
            .map_or(0, |i| {
                i + command[i..].chars().next().map_or(1, char::len_utf8)
            });
        let full = &command[from..end];
        if goes_on || !same_file(full, path) {
            continue;
        }
        if is_absolute(full) {
            return Some((at, full.to_string()));
        }
        first.get_or_insert_with(|| (at, full.to_string()));
    }
    first
}

/// Do two names agree from the end, as far as the shorter one goes? A variable
/// or `..` may stand for anything.
fn same_file(named: &str, path: &str) -> bool {
    for (a, b) in named.rsplit(['/', '\\']).zip(path.rsplit('/')) {
        if a != b {
            return a.is_empty()
                || a == "."
                || a == ".."
                || a == "~"
                || a.contains(['$', '{', '}']);
        }
    }
    true
}

/// The parts of a command that end up in a file: what a heredoc feeds into one
/// or into a script that writes, and the lines of the command that write by
/// themselves. Each part also as its language reads it, without the escapes.
///
/// ponytail: a script after `-c` or `-e` that spans several lines counts only
/// by its lines; parse quotes if such commands turn out to matter.
fn written_parts(command: &str, name: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut lines = command.lines();
    while let Some(line) = lines.next() {
        let Some(tag) = heredoc_tag(line) else {
            let script = (line.contains(" -c ") || line.contains(" -e "))
                && runs_script(line)
                && writes(line);
            let prints = line.contains("echo ") || line.contains("printf ");
            if script || edits_in_place(line) || prints && redirects_to(line, name) {
                parts.push(unescaped(line));
                parts.push(line.to_string());
            }
            continue;
        };
        let body: Vec<&str> = lines.by_ref().take_while(|l| l.trim() != tag).collect();
        let body = body.join("\n");
        if redirects_to(line, name) {
            parts.push(body);
        } else if line.contains("git apply") || line.contains("patch ") {
            let added = body.lines().filter_map(|l| l.strip_prefix('+'));
            parts.push(added.collect::<Vec<_>>().join("\n"));
        } else if (runs_script(line) || line.contains('>')) && writes(&body) {
            parts.push(unescaped(&body));
            parts.push(body);
        }
    }
    parts
}

/// The word that ends the heredoc `line` opens.
fn heredoc_tag(line: &str) -> Option<&str> {
    let (_, rest) = line.split_once("<<")?;
    let rest = rest.strip_prefix('-').unwrap_or(rest).trim_start();
    let rest = rest.trim_start_matches(['\'', '"', '\\']);
    let end = rest
        .find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(rest.len());
    Some(&rest[..end]).filter(|t| !t.is_empty())
}

fn runs_script(line: &str) -> bool {
    const RUNS: [&str; 8] = ["node", "bun", "deno", "ruby", "perl", "sh", "bash", "zsh"];
    line.split(|c: char| !c.is_alphanumeric() && c != '.')
        .any(|w| w.starts_with("python") || RUNS.contains(&w))
}

fn writes(script: &str) -> bool {
    ["write(", "write_text(", "write_bytes(", "writeFile"]
        .iter()
        .any(|w| script.contains(w))
        || edits_in_place(script)
}

fn edits_in_place(script: &str) -> bool {
    [
        "sed -i",
        "sed -E -i",
        "sed -n -i",
        "perl -i",
        "perl -pi",
        "perl -0pi",
    ]
    .iter()
    .any(|w| script.contains(w))
}

/// Does a shell line send its output into the file, or into one whose name is
/// a variable?
fn redirects_to(line: &str, name: &str) -> bool {
    let into = |rest: &str| {
        let to = word(rest.trim_start_matches(['>', '|']).trim_start());
        let last = to.rsplit(['/', '\\']).next().unwrap_or(to);
        last == name || last.contains('$')
    };
    line.match_indices('>').any(|(i, _)| into(&line[i..]))
        || line
            .split_once("tee ")
            .is_some_and(|(_, r)| into(r.trim_start_matches("-a ")))
}

/// `text` with the escapes most languages share taken out.
fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, chars.clone().next()) {
            ('\\', Some(next)) if next == 'n' || next == 't' || next.is_ascii_punctuation() => {
                chars.next();
                out.push(match next {
                    'n' => '\n',
                    't' => '\t',
                    other => other,
                });
            }
            _ => out.push(c),
        }
    }
    out
}

/// Does `part` hold `line` as a line of its own: between line ends or the
/// delimiters of a string or a `sed` expression?
fn holds_line(part: &str, line: &str) -> bool {
    let edge = |c: Option<char>| c.is_none_or(|c| "\n\r\"'`\\/|#".contains(c));
    let blank = [' ', '\t'];
    part.match_indices(line).any(|(at, _)| {
        edge(part[..at].trim_end_matches(blank).chars().next_back())
            && edge(
                part[at + line.len()..]
                    .trim_start_matches(blank)
                    .chars()
                    .next(),
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "let retries = seven_of(\"them\");";

    fn wrote(command: &str) -> Option<String> {
        let text = LocalText {
            path: "src/a/mod.rs",
            line: LINE,
            hunk: vec![LINE],
            need: 1,
        };
        written_by(command, "/repo", &text).map(|w| w.path)
    }

    #[test]
    fn commands_that_write_the_line_are_told_from_those_that_hold_it() {
        let body = format!("<<'E'\n{LINE}\nE");
        for (command, path) in [
            (format!("cat > src/a/mod.rs {body}"), "/repo/src/a/mod.rs"),
            (format!("tee -a src/a/mod.rs {body}"), "/repo/src/a/mod.rs"),
            (
                format!("cd /w && cat > src/a/mod.rs {body}\ncd /x"),
                "/w/src/a/mod.rs",
            ),
            (
                format!("cd src; cat > a/mod.rs {body}"),
                "/repo/src/a/mod.rs",
            ),
            (format!("cat > \"$D/a/mod.rs\" {body}"), "/repo/$D/a/mod.rs"),
            (
                format!("git apply <<'E'\n+++ b/src/a/mod.rs\n+{LINE}\nE"),
                "/repo/b/src/a/mod.rs",
            ),
            (
                format!("sed -i 's|old|{LINE}|' src/a/mod.rs"),
                "/repo/src/a/mod.rs",
            ),
            (
                format!("echo '{LINE}' >> src/a/mod.rs"),
                "/repo/src/a/mod.rs",
            ),
            (
                format!("node -e 'fs.writeFileSync(\"src/a/mod.rs\", `{LINE}`)'"),
                "/repo/src/a/mod.rs",
            ),
        ] {
            assert_eq!(wrote(&command).as_deref(), Some(path), "{command}");
        }
        for command in [
            // Another file, by its folder or its name.
            format!("cat > src/b/mod.rs {body}"),
            format!("cat > src/a/mod.rs.bak {body}"),
            format!("cat > src/a/old_mod.rs {body}"),
            // The line is only a part of what was written, or was taken away.
            format!("cat > src/a/mod.rs <<'E'\nif x {{ {LINE} }}\nE"),
            format!("git apply <<'E'\n+++ b/src/a/mod.rs\n-{LINE}\nE"),
            // Read or printed.
            format!("grep '{LINE}' src/a/mod.rs"),
            format!("grep -e 'fs.writeFile(`{LINE}`)' src/a/mod.rs"),
            format!("echo '{LINE}'; cat src/a/mod.rs > /dev/null"),
            format!("git commit -F - src/a/mod.rs {body}"),
        ] {
            assert_eq!(wrote(&command), None, "{command}");
        }
    }
}
