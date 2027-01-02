//! `wend why <file>:<line>`: which session wrote a committed line. Git
//! gives the commit and the hunk; only 64-bit hashes of the hunk's lines,
//! never code or paths, are matched against the local index, the user's
//! cloud and their teams.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wend_core::search::SearchFilters;
use wend_core::store::{why_subagents, LocalText, Store};
use wend_core::why::{line_hash, order, path_hash, root_hash, subagent_parent, WhyHit, WhyQuery};

use crate::cloud::{self, Client};
use crate::render::{safe, shell_quote};
use crate::{sync, team};

/// At most this many hunk lines are hashed.
const MAX_LINES: usize = 200;
/// Hits asked of each source, and kept after the merge.
const LIMIT: usize = 10;

/// `src/a.rs:42` -> (`src/a.rs`, 42).
pub(crate) fn parse_target(s: &str) -> Result<(PathBuf, usize)> {
    let (file, line) = s
        .rsplit_once(':')
        .ok_or_else(|| anyhow!("give a file and a line, like `wend why src/main.rs:42`"))?;
    let line: usize = line
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| anyhow!("'{line}' is not a line number; lines start at 1"))?;
    if file.is_empty() {
        bail!("give a file and a line, like `wend why src/main.rs:42`");
    }
    Ok((PathBuf::from(file), line))
}

/// What `git blame --porcelain` says about one line.
#[derive(Debug, PartialEq)]
pub(crate) struct Blame {
    /// `None` when the line is not committed yet.
    pub(crate) sha: Option<String>,
    /// The line's number in the commit that introduced it.
    pub(crate) orig_line: usize,
    /// The file's path in that commit, relative to the repository root.
    pub(crate) orig_path: String,
    /// Its path in the parent commit (`previous`), when it had one.
    pub(crate) prev_path: Option<String>,
    pub(crate) author: String,
    /// Seconds since the epoch.
    pub(crate) author_time: i64,
    pub(crate) committer_time: i64,
    /// The line itself.
    pub(crate) line: String,
}

/// Parse `git blame --porcelain` output for one line.
pub(crate) fn parse_blame(out: &str) -> Result<Blame> {
    let mut lines = out.lines();
    let first = lines
        .next()
        .ok_or_else(|| anyhow!("git blame printed nothing"))?;
    let mut head = first.split(' ');
    let sha = head.next().unwrap_or_default();
    let orig_line = head
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| anyhow!("unexpected git blame output"))?;
    let mut b = Blame {
        sha: (!sha.bytes().all(|c| c == b'0')).then(|| sha.to_string()),
        orig_line,
        orig_path: String::new(),
        prev_path: None,
        author: String::new(),
        author_time: 0,
        committer_time: 0,
        line: String::new(),
    };
    for l in lines {
        if let Some(line) = l.strip_prefix('\t') {
            b.line = line.to_string();
            break;
        }
        let (key, value) = l.split_once(' ').unwrap_or((l, ""));
        match key {
            "author" => b.author = value.to_string(),
            "author-time" => b.author_time = value.parse().unwrap_or(0),
            "committer-time" => b.committer_time = value.parse().unwrap_or(0),
            "filename" => b.orig_path = unquote(value),
            "previous" => b.prev_path = value.split_once(' ').map(|(_, p)| unquote(p)),
            _ => {}
        }
    }
    if b.orig_path.is_empty() {
        bail!("unexpected git blame output (no file name)");
    }
    Ok(b)
}

/// A path as git prints it: C-quoted (`"caf\303\251 \"q\".rs"`) when it
/// holds a quote, a backslash or a control character, else as is.
pub(crate) fn unquote(s: &str) -> String {
    let Some(inner) = s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) else {
        return s.to_string();
    };
    let mut out = Vec::with_capacity(inner.len());
    let mut bytes = inner.bytes().peekable();
    while let Some(b) = bytes.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match bytes.next() {
            Some(d @ b'0'..=b'7') => {
                let mut v = u32::from(d - b'0');
                for _ in 0..2 {
                    if let Some(n) = bytes.next_if(|n| (b'0'..=b'7').contains(n)) {
                        v = v * 8 + u32::from(n - b'0');
                    }
                }
                out.push(v as u8);
            }
            Some(b'n') => out.push(b'\n'),
            Some(b't') => out.push(b'\t'),
            Some(b'r') => out.push(b'\r'),
            Some(b'a') => out.push(7),
            Some(b'b') => out.push(8),
            Some(b'f') => out.push(12),
            Some(b'v') => out.push(11),
            Some(other) => out.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One hunk: the removed lines' numbers in the old file and the added lines'
/// in the new one, either of them empty.
#[derive(Debug, PartialEq)]
pub(crate) struct Hunk {
    pub(crate) old: Range<usize>,
    pub(crate) new: Range<usize>,
}

/// The line ranges of a `--unified=0` diff, read by position: each
/// `@@ -a,b +c,d @@` header is followed by exactly `b` removed and `d`
/// added lines (plus `\ No newline` markers), so a code line that looks like
/// a header is never mistaken for one.
pub(crate) fn parse_hunks(diff: &str) -> Vec<Hunk> {
    let count = |part: &str| -> Option<(usize, usize)> {
        let (start, len) = part.split_once(',').unwrap_or((part, "1"));
        Some((start.parse().ok()?, len.parse().ok()?))
    };
    let mut out = Vec::new();
    let mut lines = diff.lines();
    while let Some(line) = lines.next() {
        let Some(rest) = line.strip_prefix("@@ -") else {
            continue;
        };
        let mut parts = rest.split(' ');
        let (Some(old), Some(new)) = (
            parts.next().and_then(count),
            parts
                .next()
                .and_then(|p| p.strip_prefix('+'))
                .and_then(count),
        ) else {
            continue;
        };
        let mut left = old.1 + new.1;
        while left > 0 {
            match lines.next() {
                Some(l) if l.starts_with('\\') => {}
                Some(_) => left -= 1,
                None => break,
            }
        }
        out.push(Hunk {
            old: old.0..old.0 + old.1,
            new: new.0..new.0 + new.1,
        });
    }
    out
}

/// The lines to hash for `target` (1-based): the added lines of the hunk
/// that contains it, at most [`MAX_LINES`] around it; the target alone when
/// no hunk holds it.
pub(crate) fn hunk_lines(hunks: &[Hunk], target: usize) -> Range<usize> {
    let Some(h) = hunks.iter().find(|h| h.new.contains(&target)) else {
        return target..target + 1;
    };
    let start = target
        .saturating_sub(MAX_LINES / 2)
        .max(h.new.start)
        .min(h.new.end.saturating_sub(MAX_LINES).max(h.new.start));
    start..h.new.end.min(start + MAX_LINES)
}

/// The hunk's lines from the whole file, minus every line that intersects
/// a redaction range (byte ranges of `text`). `None` when the target line
/// itself intersects one: it cannot be traced without leaking it.
pub(crate) fn kept_lines<'a>(
    text: &'a str,
    lines: Range<usize>,
    target: usize,
    redacted: &[Range<usize>],
) -> Option<(Vec<&'a str>, &'a str)> {
    let mut kept = Vec::new();
    let mut target_text = None;
    let mut at = 0usize;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let n = i + 1;
        let span = at..at + line.len();
        at = span.end;
        if !lines.contains(&n) && n != target {
            continue;
        }
        let hit = redacted
            .iter()
            .any(|r| r.start < span.end && span.start < r.end);
        let body = line.trim_end_matches(['\n', '\r']);
        if n == target {
            if hit {
                return None;
            }
            target_text = Some(body);
        }
        if lines.contains(&n) && !hit {
            kept.push(body);
        }
    }
    Some((kept, target_text?))
}

/// The target line's commit, hunk and historical file, from git.
pub(crate) struct Traced {
    pub(crate) blame: Blame,
    /// The path as asked, relative to the current directory.
    pub(crate) current: String,
    /// The blamed version is binary: nothing is sent.
    pub(crate) binary: bool,
    /// The checkout's root, as `git rev-parse --show-toplevel` prints it.
    pub(crate) root: PathBuf,
    /// The file as of the blamed commit (or the working file, uncommitted).
    pub(crate) text: String,
    pub(crate) lines: Range<usize>,
    /// The lines, as hashes, that the commit took out and put in more often:
    /// copies.
    pub(crate) copied: HashSet<i64>,
}

fn git(dir: &Path, args: &[&str], what: &str) -> Result<String> {
    sync::git(dir, args).ok_or_else(|| anyhow!("{what} failed"))
}

/// Settings no user config may change: unquoted paths, no colour, no
/// merged hunks, standard prefixes.
const PINNED: [&str; 8] = [
    "-c",
    "core.quotePath=false",
    "-c",
    "color.ui=never",
    "-c",
    "diff.noprefix=false",
    "-c",
    "diff.interHunkContext=0",
];

fn pinned<'a>(args: &[&'a str]) -> Vec<&'a str> {
    PINNED.iter().copied().chain(args.iter().copied()).collect()
}

/// Commits [`written`] goes back over at most.
const MAX_MOVES: usize = 20;

/// The commit that wrote the line, where blame named one that only moved or
/// indented it. Lost is better than invented: a line is followed only to a
/// place where it read the same and which the commit took it out of, and only
/// when the commit added it no more often than it took it out. Any other line
/// was typed or pasted again, and belongs to whoever did that.
fn written(root: &Path, mut blame: Blame) -> Blame {
    for _ in 0..MAX_MOVES {
        match before_move(root, &blame) {
            Some(older) => blame = older,
            None => break,
        }
    }
    blame
}

/// How often a diff adds each line and how often it takes it out, by hash.
fn added_and_taken(diff: &str) -> HashMap<i64, (usize, usize)> {
    let mut counts = HashMap::new();
    for l in diff.lines() {
        let (added, taken) = match l.as_bytes().first() {
            Some(b'+') => (1, 0),
            Some(b'-') => (0, 1),
            _ => continue,
        };
        if let Some(hash) = line_hash(&l[1..]) {
            let c: &mut (usize, usize) = counts.entry(hash).or_default();
            *c = (c.0 + added, c.1 + taken);
        }
    }
    counts
}

/// One step of [`written`]: blame for the place the commit took the line from.
fn before_move(root: &Path, blame: &Blame) -> Option<Blame> {
    let sha = blame.sha.as_deref()?;
    let ask = |flags: &[&str], line: usize, rev: &str, path: &str| {
        let range = format!("{line},{line}");
        let mut args = vec!["blame", "--porcelain"];
        args.extend(flags);
        args.extend(["-L", &range, rev, "--", path]);
        parse_blame(&sync::git(root, &pinned(&args))?).ok()
    };
    // This one commit alone: a line it did not write is blamed on its parent,
    // with the place it had there. 20 letters and digits make a line its own,
    // in another file too (git wants 40 there): shorter ones are common.
    let old = ask(
        &["-w", "-M20", "-C20"],
        blame.orig_line,
        &format!("{sha}^!"),
        &blame.orig_path,
    )?;
    let parent = old.sha.as_deref().filter(|p| *p != sha)?;
    let diff = |path: &str| {
        let args = [
            "diff",
            parent,
            sha,
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--unified=0",
            "--inter-hunk-context=0",
            "--",
            path,
        ];
        sync::git(root, &pinned(&args))
    };
    let taken = parse_hunks(&diff(&format!(":(top,literal){}", old.orig_path))?)
        .iter()
        .any(|h| h.old.contains(&old.orig_line));
    if !taken {
        return None;
    }
    // A line that `-w` takes for the same, but that reads differently, was not
    // taken out either.
    let counts = added_and_taken(&diff(":/")?);
    let (added, taken) = counts.get(&line_hash(&blame.line)?)?;
    if added > taken {
        return None;
    }
    ask(&[], old.orig_line, parent, &old.orig_path)
}

/// The line of a file git does not know yet, as blame gives an uncommitted one.
fn untracked(here: &Path, file: &Path, root: &Path, line: usize) -> Option<Blame> {
    // Asked in the file's own folder: the current one may be in another repository.
    let real = sync::plain_path(&std::fs::canonicalize(here.join(file)).ok()?);
    let known = ["ls-files", "--error-unmatch", "--", &real];
    if sync::git(Path::new(&real).parent()?, &known).is_some() {
        return None;
    }
    let text = std::fs::read(&real).ok()?;
    let text = String::from_utf8_lossy(&text);
    Some(Blame {
        sha: None,
        orig_line: line,
        orig_path: Path::new(&real)
            .strip_prefix(root)
            .ok()?
            .to_string_lossy()
            .replace('\\', "/"),
        prev_path: None,
        author: String::new(),
        author_time: 0,
        committer_time: 0,
        line: text.lines().nth(line.checked_sub(1)?)?.to_string(),
    })
}

/// Run git for `file:line`, `file` relative to `here` (the current
/// directory).
pub(crate) fn trace(here: &Path, file: &Path, line: usize) -> Result<Traced> {
    let here = here.to_path_buf();
    let dir = match file.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(p) => here.join(p),
        None => here.clone(),
    };
    let root = sync::git(&dir, &["rev-parse", "--show-toplevel"])
        .map(|t| PathBuf::from(t.trim_end_matches(['\n', '\r'])))
        .ok_or_else(|| {
            anyhow!(
                "run `wend why` inside the git repository that holds {}",
                file.display()
            )
        })?;
    // The root as agents write absolute paths: canonical (long names, real
    // folders), and on Windows `C:\x` rather than git's `C:/x` or a verbatim
    // `\\?\C:\x`, so `root_hash` meets the edits' own prefixes.
    let root = PathBuf::from(sync::plain_path(
        &std::fs::canonicalize(&root).unwrap_or(root),
    ));
    let range = format!("{line},{line}");
    let path = here.join(file);
    let path = path.to_string_lossy();
    let current = file.to_string_lossy().into_owned();
    let blamed = git(
        &here,
        &pinned(&["blame", "--porcelain", "-L", &range, "--", &path]),
        &format!(
            "git blame of {}:{line} (is the line inside the file?)",
            file.display()
        ),
    );
    let blame = match blamed {
        Ok(b) => parse_blame(&b)?,
        Err(e) => untracked(&here, file, &root, line).ok_or(e)?,
    };
    let Some(sha) = blame.sha.clone() else {
        let bytes = std::fs::read(here.join(file))
            .with_context(|| format!("reading {}", file.display()))?;
        return Ok(Traced {
            lines: line..line + 1,
            blame: Blame {
                orig_line: line,
                ..blame
            },
            current,
            root,
            binary: bytes.contains(&0),
            copied: HashSet::new(),
            text: String::from_utf8_lossy(&bytes).into_owned(),
        });
    };
    let blame = written(&root, blame);
    let sha = blame.sha.clone().unwrap_or(sha);
    let parents = git(
        &root,
        &["rev-list", "--parents", "-n", "1", &sha],
        "git rev-list",
    )?;
    let merge = parents.split_whitespace().count() > 2;
    // Both names, with rename detection: a renamed file with a one-line edit
    // is that one line, not a whole new file.
    let new_path = format!(":(top,literal){}", blame.orig_path);
    let old_path = blame
        .prev_path
        .as_ref()
        .filter(|p| **p != blame.orig_path)
        .map(|p| format!(":(top,literal){p}"));
    let first = format!("{sha}^1");
    let mut args: Vec<&str> = if merge {
        vec!["diff", &first, &sha]
    } else {
        vec!["show", "--no-show-signature", "--format=", &sha]
    };
    args.extend([
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--unified=0",
        "--inter-hunk-context=0",
        "-M",
        "--",
        &new_path,
    ]);
    args.extend(old_path.as_deref());
    let diff = git(&root, &pinned(&args), "git diff of the blamed commit")?;
    let lines = hunk_lines(&parse_hunks(&diff), blame.orig_line);
    let text = git(
        &root,
        &pinned(&["show", &format!("{sha}:{}", blame.orig_path)]),
        "reading the file at the blamed commit",
    )?;
    Ok(Traced {
        copied: added_and_taken(&diff)
            .into_iter()
            .filter(|(_, (added, taken))| *taken > 0 && added > taken)
            .map(|(hash, _)| hash)
            .collect(),
        binary: text.contains('\0') || diff.lines().any(|l| l.starts_with("Binary files ")),
        blame,
        current,
        root,
        text,
        lines,
    })
}

/// What is sent: numbers, and the checkout's fingerprint (root commit and
/// server remotes) so a teammate's session of the same repository counts.
#[derive(Debug, Serialize)]
pub(crate) struct Request {
    hashes: Vec<i64>,
    target: i64,
    commit_time: Option<i64>,
    /// The blamed file's repository-relative path, hashed.
    path_hash: i64,
    /// The checkout's absolute root, hashed: an edit under it is this
    /// repository, whatever folder its session ran in.
    root_hash: i64,
    root_commit: String,
    remotes: Vec<String>,
    limit: usize,
    /// How many of the hashes a session must have written to be the writer.
    #[serde(skip)]
    need: usize,
}

/// A writer matches one line beside the target, when more was sent: a common
/// line (`return Ok(());`) written elsewhere in the file alone confirms
/// nothing. When the target also stands outside the commit's own lines, or is
/// a copy, the commit may only have repeated it, so a writer needs a line that
/// was not there; if there is none, no session can be told apart and none is
/// confirmed.
fn lines_needed(hashes: &[i64], target: i64, t: &Traced) -> usize {
    let mut outside: HashSet<i64> = t
        .text
        .lines()
        .enumerate()
        .filter(|(i, _)| !t.lines.contains(&(i + 1)))
        .filter_map(|(_, l)| line_hash(l))
        .collect();
    outside.extend(&t.copied);
    if outside.contains(&target) {
        1 + hashes.iter().filter(|h| outside.contains(h)).count()
    } else {
        hashes.len().min(2)
    }
}

impl Request {
    /// Is a checkout with this fingerprint the asking repository: the same root
    /// commit, or a shared remote? Agents often edit in a worktree beside the
    /// checkout they were started in.
    fn same_repo(&self, f: &sync::Fingerprint) -> bool {
        let root = f.root_commit.as_deref();
        root.is_some_and(|r| !r.is_empty() && r == self.root_commit)
            || wend_core::remote::normalize_set(&f.remotes)
                .iter()
                .any(|r| self.remotes.contains(r))
    }

    fn query(&self) -> WhyQuery {
        WhyQuery {
            hashes: self.hashes.clone(),
            target: self.target,
            commit_time: self.commit_time,
            path_hash: Some(self.path_hash),
            root_hash: Some(self.root_hash),
            limit: self.limit,
        }
    }
}

/// Why a line was not traced.
#[derive(Debug, PartialEq)]
pub(crate) enum Untraced {
    /// The file or the line looks like it holds a secret.
    Sensitive,
    /// The line is too short or only punctuation.
    Generic,
    /// The file is binary.
    Binary,
}

/// The request for a traced line, or why nothing may be sent.
pub(crate) fn request(t: &Traced) -> std::result::Result<Request, Untraced> {
    // The name then and now: a file renamed to `.env` sends nothing.
    if [&t.blame.orig_path, &t.current]
        .iter()
        .any(|p| wend_core::scrub::is_sensitive_path(p))
    {
        return Err(Untraced::Sensitive);
    }
    if t.binary {
        return Err(Untraced::Binary);
    }
    let ranges: Vec<Range<usize>> = wend_core::scrub::secret_ranges(&t.text)
        .into_iter()
        .map(|(a, b)| a..b)
        .collect();
    let (kept, target_text) = kept_lines(&t.text, t.lines.clone(), t.blame.orig_line, &ranges)
        .ok_or(Untraced::Sensitive)?;
    let target = line_hash(target_text).ok_or(Untraced::Generic)?;
    let mut hashes: Vec<i64> = kept.iter().filter_map(|l| line_hash(l)).collect();
    hashes.push(target);
    hashes.sort_unstable();
    hashes.dedup();
    let (root_commit, remotes) = sync::compute_fingerprint(&t.root)
        .map(|f| {
            (
                f.root_commit.unwrap_or_default(),
                // The same list uploads send, so the server's share rule
                // compares like with like.
                wend_core::remote::normalize_set(&f.remotes),
            )
        })
        .unwrap_or_default();
    Ok(Request {
        need: lines_needed(&hashes, target, t),
        hashes,
        target,
        commit_time: t.blame.sha.as_ref().map(|_| t.blame.committer_time * 1000),
        // Porcelain blame's path is already relative to the repository root.
        path_hash: path_hash(&t.blame.orig_path),
        root_hash: root_hash(&t.root.to_string_lossy()),
        root_commit,
        remotes,
        limit: LIMIT,
    })
}

/// The text behind the request's hashes, so without any secret line.
fn local_text<'a>(req: &Request, t: &'a Traced) -> LocalText<'a> {
    let hunk = t.text.lines().enumerate().filter(|(i, l)| {
        t.lines.contains(&(i + 1)) && line_hash(l).is_some_and(|h| req.hashes.contains(&h))
    });
    LocalText {
        path: &t.blame.orig_path,
        line: &t.blame.line,
        hunk: hunk.map(|(_, l)| l).collect(),
        need: req.need,
    }
}

/// A hit and where it came from.
#[derive(Debug, Serialize)]
pub(crate) struct Found {
    #[serde(flatten)]
    hit: WhyHit,
    /// `local`, `cloud` (your own) or `teammate`.
    from: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    member: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    team: Option<String>,
    /// Set when a subagent of the session wrote it.
    #[serde(skip_serializing_if = "Option::is_none")]
    subagent: Option<Subagent>,
    /// Set when no edit but a shell command holds the line: a guess from its
    /// text, never confirmed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    likely: bool,
    /// The team's id, for the printed `wend show --team` (names can be
    /// anything; ids are plain).
    #[serde(skip)]
    team_id: Option<String>,
    /// Wrote the target line, in this repository, at or before the commit:
    /// the only hit that may be called the writer.
    confirmed: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct Subagent {
    id: String,
    /// Its transcript, on this machine.
    file: String,
    /// The prompt it was given, cut short.
    task: Option<String>,
}

/// [`Found::confirmed`]; `before_commit` is true when there is no commit
/// time, `need` is [`Request::need`].
fn confirmed(h: &WhyHit, need: usize) -> bool {
    h.target && h.qualified && h.before_commit && h.matched >= need
}

#[derive(Deserialize)]
struct TeamHit {
    #[serde(flatten)]
    hit: WhyHit,
    member: String,
    #[serde(default)]
    team: String,
}

/// One list in the one order, a session once (its best hit); `need` is
/// [`Request::need`].
pub(crate) fn merge(mut all: Vec<Found>, need: usize) -> Vec<Found> {
    // Without the target line, a match in another repository is a common line
    // (`Ok(())`), not a trace of this commit.
    all.retain(|f| f.hit.target || f.hit.qualified);
    // An edit is better evidence than a command, unless it cannot be the writer:
    // it may be of another file or repository, or came after the commit.
    let doubt = |f: &Found| match (f.hit.target, f.hit.before_commit) {
        (false, _) => 0,
        (true, true) => 2 * u8::from(!f.hit.qualified) + u8::from(f.likely),
        (true, false) => 4,
    };
    all.sort_by(|a, b| {
        b.hit
            .target
            .cmp(&a.hit.target)
            .then(doubt(a).cmp(&doubt(b)))
            .then(order(&a.hit, &b.hit))
    });
    let mut seen = HashSet::new();
    all.retain(|f| seen.insert(f.hit.session_id.clone()));
    all.truncate(LIMIT);
    for f in &mut all {
        f.confirmed = !f.likely && confirmed(&f.hit, need);
    }
    // The writer is known: what commands hold adds nothing.
    if all.iter().any(|f| f.confirmed) {
        all.retain(|f| !f.likely);
    }
    all
}

/// What every source answered, the caller's email, and a warning per cloud
/// or team request that failed (local results still count).
struct Answers {
    found: Vec<Found>,
    me: Option<String>,
    warnings: Vec<String>,
}

/// What this machine knows: the index, and the subagent transcripts, read now
/// for the blamed line's own text. A subagent's hit is reported as its parent
/// session's.
fn ask_local(req: &Request, store: &Store, text: &LocalText) -> Result<Vec<Found>> {
    let folder_in_repo = |dir: &str| match sync::fingerprint(dir) {
        Some(f) => Some(req.same_repo(&f)),
        None => Path::new(dir).is_dir().then_some(false),
    };
    let in_repo = |transcript: &str| {
        let project = store.project_path_of(transcript).ok().flatten();
        project.is_some_and(|p| folder_in_repo(&p) == Some(true))
    };
    let mut hits = Vec::new();
    let edits = store.why(&req.query(), &SearchFilters::default(), &in_repo)?;
    let commands = store.why_commands(text, &req.query(), &folder_in_repo)?;
    let known = edits.into_iter().map(|h| (h, false));
    for (hit, likely) in known.chain(commands.into_iter().map(|h| (h, true))) {
        // With `wend index --include-subagents` a subagent is in the index too.
        let transcript = Path::new(&hit.file_path);
        let sub = match subagent_parent(transcript) {
            Some(parent) => {
                let task = hit.ask.clone().map(|a| one_line(&a, 300));
                let start = store.started_at(&hit.file_path)?;
                let sub = Subagent {
                    id: hit.session_id.clone(),
                    file: hit.file_path.clone(),
                    task,
                };
                Some((parent.to_string(), start, sub))
            }
            None => None,
        };
        hits.push((hit, sub, likely));
    }
    let projects = wend_core::config::projects_dir()?;
    for s in why_subagents(&projects, text, &req.query(), &folder_in_repo)? {
        let Some(parent) = subagent_parent(&s.transcript) else {
            continue;
        };
        let sub = Subagent {
            id: s.hit.session_id.clone(),
            file: s.transcript.to_string_lossy().into_owned(),
            task: s.task,
        };
        hits.push((s.hit, Some((parent.to_string(), s.start, sub)), s.likely));
    }
    let mut found = Vec::new();
    for (mut hit, sub, likely) in hits {
        // A command may name its file relative to a folder that was already asked about.
        hit.qualified &= likely || not_elsewhere(req, &hit.file);
        let sub = match sub {
            Some((parent, start, sub)) => {
                store.to_parent(&mut hit, &parent, start)?;
                Some(sub)
            }
            None => None,
        };
        found.push(Found {
            hit,
            from: "local",
            member: None,
            team: None,
            team_id: None,
            subagent: sub,
            likely,
            confirmed: false,
        });
    }
    Ok(found)
}

/// An uploaded subagent is known to a server by its own id: dropped when its
/// transcript was found here, under its parent. The server recorded the
/// repository at upload, so its word counts where the folders are gone by now.
fn drop_uploaded(req: &Request, found: &mut Vec<Found>) {
    let (mut here, mut vouched) = (HashSet::new(), HashSet::new());
    for f in found.iter() {
        if let Some(s) = &f.subagent {
            here.insert(s.id.clone());
        } else if f.from != "local" && f.hit.target && f.hit.qualified {
            vouched.insert(f.hit.session_id.clone());
        }
    }
    found.retain(|f| f.from == "local" || !here.contains(&f.hit.session_id));
    for f in found.iter_mut() {
        if f.subagent.as_ref().is_some_and(|s| vouched.contains(&s.id)) {
            f.hit.qualified |= not_elsewhere(req, &f.hit.file);
        }
    }
}

/// Does the folder of an edited file not speak against this repository? An
/// agent can also edit a repository beside its own.
fn not_elsewhere(req: &Request, file: &str) -> bool {
    Path::new(file)
        .parent()
        .and_then(|d| sync::fingerprint(&d.to_string_lossy()))
        .is_none_or(|f| req.same_repo(&f))
}

/// Ask every source in scope: this machine; logged in and not `--local`, the
/// own cloud and each team (only `team` when given). `text` is for this machine
/// alone: only `req` is sent.
fn ask(req: &Request, text: &LocalText, team: Option<&str>, local: bool) -> Result<Answers> {
    let mut all = Vec::new();
    let cloud = !local && cloud::logged_in();
    if team.is_none() {
        match crate::fresh::open() {
            Ok(store) => all = ask_local(req, &store, text)?,
            Err(e) if !cloud => return Err(e),
            Err(_) => {}
        }
    }
    let mut answers = Answers {
        found: all,
        me: None,
        warnings: Vec::new(),
    };
    if cloud {
        sync::spawn_background();
        if let Err(e) = ask_cloud(req, team, &mut answers) {
            answers
                .warnings
                .push(format!("wend cloud not searched: {e:#}"));
        }
    }
    drop_uploaded(req, &mut answers.found);
    Ok(answers)
}

/// The own cloud (unless `team` narrows) and each team; a failed team is a
/// warning, the others still count.
fn ask_cloud(req: &Request, team: Option<&str>, a: &mut Answers) -> Result<()> {
    #[derive(Deserialize)]
    struct Hits<T> {
        hits: Vec<T>,
    }
    let client = Client::load()?;
    let body = serde_json::to_value(req)?;
    if team.is_none() {
        match client.post_json::<Hits<WhyHit>>("/v1/why", &body) {
            Ok(own) => a.found.extend(own.hits.into_iter().map(|hit| Found {
                hit,
                from: "cloud",
                member: None,
                team: None,
                team_id: None,
                subagent: None,
                likely: false,
                confirmed: false,
            })),
            Err(e) => a.warnings.push(format!("your cloud not searched: {e:#}")),
        }
    }
    let (teams, me) = team::why_teams(&client, team)?;
    a.me = me;
    for (id, name) in teams {
        match client.post_json::<Hits<TeamHit>>(&format!("/v1/teams/{}/why", team::seg(&id)), &body)
        {
            Ok(got) => a.found.extend(got.hits.into_iter().map(|h| Found {
                hit: h.hit,
                from: "teammate",
                member: Some(h.member),
                team: Some(if h.team.is_empty() {
                    name.clone()
                } else {
                    h.team
                }),
                team_id: Some(id.clone()),
                subagent: None,
                likely: false,
                confirmed: false,
            })),
            Err(e) => a.warnings.push(format!("team {name} not searched: {e:#}")),
        }
    }
    Ok(())
}

/// `--team` reads wend cloud, so it needs a login.
fn check_scope(team: Option<&str>, logged_in: bool) -> Result<()> {
    if team.is_some() && !logged_in {
        bail!("--team needs wend cloud; run wend login first");
    }
    Ok(())
}

pub fn run(target: &str, team: Option<String>, local: bool, json: bool) -> Result<()> {
    let (file, line) = parse_target(target)?;
    check_scope(team.as_deref(), cloud::logged_in())?;
    let here = std::env::current_dir().context("reading the current directory")?;
    let t = trace(&here, &file, line)?;
    let (hits, me, warnings, untraced) = match request(&t) {
        Ok(req) => {
            let a = ask(&req, &local_text(&req, &t), team.as_deref(), local)?;
            (merge(a.found, req.need), a.me, a.warnings, None)
        }
        Err(u) => (Vec::new(), None, Vec::new(), Some(u)),
    };
    for w in &warnings {
        eprintln!("{}", safe(&format!("warning: {w}")));
    }
    if json {
        let mut v = report_json(target, &t.blame, untraced.as_ref(), &hits);
        v["warnings"] = json!(warnings);
        println!("{v}");
    } else {
        for l in report_text(target, &t.blame, untraced.as_ref(), &hits, me.as_deref()) {
            println!("{}", safe(&l));
        }
    }
    Ok(())
}

fn report_json(target: &str, b: &Blame, untraced: Option<&Untraced>, hits: &[Found]) -> Value {
    json!({
        "target": target,
        "commit": b.sha,
        "author": b.author,
        "author_time": b.author_time * 1000,
        "sensitive": untraced == Some(&Untraced::Sensitive),
        "too_generic": untraced == Some(&Untraced::Generic),
        "binary": untraced == Some(&Untraced::Binary),
        "hits": hits,
    })
}

fn day(ms: Option<i64>) -> String {
    ms.and_then(chrono::DateTime::from_timestamp_millis)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "?".into())
}

/// `you` or the teammate's email.
fn who<'a>(f: &'a Found, me: Option<&str>) -> &'a str {
    match f.member.as_deref() {
        Some(m) if Some(m) != me => m,
        _ => "you",
    }
}

/// How to read the session: `wend show <id>` plus the team flags.
fn show_cmd(f: &Found) -> String {
    // A parent that is not in the index cannot be shown; its subagent's
    // transcript is what there is.
    if let Some(s) = f.subagent.as_ref().filter(|_| f.hit.file_path.is_empty()) {
        return s.file.clone();
    }
    match (&f.team, &f.member) {
        (Some(t), Some(m)) => format!(
            "wend show {} --team {} --member {}",
            shell_quote(&f.hit.session_id),
            shell_quote(f.team_id.as_ref().unwrap_or(t)),
            shell_quote(m)
        ),
        _ => format!("wend show {}", shell_quote(&f.hit.session_id)),
    }
}

fn one_line(s: &str, n: usize) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= n {
        joined
    } else {
        format!("{}...", joined.chars().take(n).collect::<String>())
    }
}

fn report_text(
    target: &str,
    b: &Blame,
    untraced: Option<&Untraced>,
    hits: &[Found],
    me: Option<&str>,
) -> Vec<String> {
    let blamed = match &b.sha {
        Some(sha) => format!(
            "git blame: {}, {} (commit {})",
            b.author,
            day(Some(b.author_time * 1000)),
            &sha[..sha.len().min(10)]
        ),
        None => "not committed yet".to_string(),
    };
    match untraced {
        Some(Untraced::Sensitive) => {
            return vec![format!(
                "{target} looks sensitive (it or its file may hold a secret), so it was not traced; nothing was sent"
            )]
        }
        Some(Untraced::Generic) => {
            return vec![format!(
                "{target} is too short or generic to trace; nothing was sent ({blamed})"
            )]
        }
        Some(Untraced::Binary) => {
            return vec![format!("{target} is in a binary file; nothing was sent ({blamed})")]
        }
        None => {}
    }
    let Some(best) = hits.first() else {
        return vec![format!(
            "no session you can see in wend wrote this line ({blamed})"
        )];
    };
    let mut out = Vec::new();
    let rest: Vec<&Found>;
    if best.confirmed || best.likely {
        let h = &best.hit;
        out.push(
            format!(
                "{} session {} ({}, {})  [{}|{}] {}",
                match (best.likely, best.subagent.is_some()) {
                    (false, false) => "written in",
                    (false, true) => "written by a subagent of",
                    (true, false) => "likely written by a command in",
                    (true, true) => "likely written by a command of a subagent of",
                },
                h.session_id,
                who(best, me),
                day(h.ts.or(h.last_ts)),
                h.source,
                h.project,
                h.title
            )
            .trim_end()
            .to_string(),
        );
        if let Some(c) = &h.context {
            out.push(format!("  earlier: {}", one_line(c, 300)));
        }
        if let Some(a) = &h.ask {
            out.push(format!("  asked: {}", one_line(a, 300)));
        }
        if !h.before.trim().is_empty() {
            let writer = match best.subagent {
                Some(_) => "subagent",
                None => "agent",
            };
            let what = if best.likely { "command" } else { "edit" };
            out.push(format!(
                "  {writer}, before the {what}: {}",
                one_line(&h.before, 600)
            ));
        }
        let named = if best.likely {
            "the command names"
        } else {
            "edited"
        };
        let unsure = if best.likely && !h.qualified {
            " (maybe in another repository)"
        } else {
            ""
        };
        out.push(format!("  {named}: {}{unsure}", h.file));
        out.push(format!("  read it: {}", show_cmd(best)));
        rest = hits[1..].iter().take(2).collect();
        if !rest.is_empty() {
            out.push("other candidates:".into());
        }
    } else if best.hit.target {
        out.push("no confirmed writer; candidates:".into());
        rest = hits.iter().take(3).collect();
    } else {
        out.push("touched this commit, not this exact line:".into());
        rest = hits.iter().take(3).collect();
    }
    for f in rest {
        out.push(format!(
            "  {}{} ({}, {})  [{}|{}] {}  {}  ({})",
            if f.subagent.is_some() {
                "a subagent of "
            } else {
                ""
            },
            f.hit.session_id,
            who(f, me),
            day(f.hit.ts.or(f.hit.last_ts)),
            f.hit.source,
            f.hit.project,
            f.hit.title,
            if f.likely {
                "a command there likely wrote this line"
            } else if f.confirmed {
                "also wrote this line"
            } else if f.hit.target {
                "also wrote this line, not confirmed for this repository or commit"
            } else {
                "touched the commit"
            },
            show_cmd(f)
        ));
    }
    out.push(blamed);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_need_a_file_and_a_line() {
        assert_eq!(
            parse_target("src/a.rs:42").unwrap(),
            (PathBuf::from("src/a.rs"), 42)
        );
        assert_eq!(
            parse_target("C:\\x\\a.rs:3").unwrap(),
            (PathBuf::from("C:\\x\\a.rs"), 3)
        );
        for bad in ["src/a.rs", "src/a.rs:0", "src/a.rs:x", ":4"] {
            assert!(parse_target(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn hunks_are_read_by_position() {
        // An added line that itself reads like a header or a diff marker.
        let diff = "diff --git a/f b/f\nindex 1..2 100644\n--- a/f\n+++ b/f\n\
                    @@ -1,0 +1,2 @@\n+@@ -9,9 +9,9 @@ not a header\n++++ also code\n\
                    @@ -5 +7,0 @@\n-gone\n\
                    @@ -10,2 +9 @@\n-a\n-b\n+c\n\\ No newline at end of file\n";
        assert_eq!(
            parse_hunks(diff),
            vec![
                Hunk {
                    old: 1..1,
                    new: 1..3
                },
                Hunk {
                    old: 5..6,
                    new: 7..7
                },
                Hunk {
                    old: 10..12,
                    new: 9..10
                }
            ]
        );
    }

    #[test]
    fn the_hunk_window_holds_the_target_and_at_most_200_lines() {
        let hunks = [10..20, 100..600].map(|new| Hunk { old: 1..1, new });
        assert_eq!(hunk_lines(&hunks, 12), 10..20);
        assert_eq!(hunk_lines(&hunks, 50), 50..51, "not in a hunk: alone");
        let w = hunk_lines(&hunks, 120);
        assert!(w.contains(&120) && w.len() == 200 && w.start == 100);
        let w = hunk_lines(&hunks, 590);
        assert!(w.contains(&590) && w.len() == 200 && w.end == 600);
        let w = hunk_lines(&hunks, 350);
        assert!(w.contains(&350) && w.len() == 200);
    }

    #[test]
    fn lines_touching_a_redaction_are_dropped() {
        let text = "fn a() {}\nlet key = \"SECRET\nSTILL SECRET\";\nfn b() {}\nfn c() {}\n";
        let start = text.find("SECRET").unwrap();
        let end = text.find("\";").unwrap();
        let secret = start..end;
        let (kept, target) = kept_lines(text, 1..6, 4, std::slice::from_ref(&secret)).unwrap();
        assert_eq!(kept, vec!["fn a() {}", "fn b() {}", "fn c() {}"]);
        assert_eq!(target, "fn b() {}");
        assert!(
            kept_lines(text, 1..6, 3, std::slice::from_ref(&secret)).is_none(),
            "target hit"
        );
        // CRLF files keep their line positions.
        let crlf = "one line\r\ntwo line\r\n";
        assert_eq!(kept_lines(crlf, 1..3, 2, &[]).unwrap().1, "two line");
    }

    /// A repository with a user config that would change diff output.
    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "user.name", "Ada"],
            &["config", "user.email", "ada@x.io"],
            &["config", "color.ui", "always"],
            &["config", "diff.noprefix", "true"],
            &["config", "diff.mnemonicPrefix", "true"],
            &["config", "log.showSignature", "false"],
        ] {
            git_in(dir.path(), args);
        }
        dir
    }

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_DATE", "2026-11-01T10:00:00Z")
            .env("GIT_COMMITTER_DATE", "2026-11-01T10:00:00Z")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn commit(dir: &Path, msg: &str) {
        git_in(dir, &["add", "-A"]);
        git_in(dir, &["commit", "-q", "-m", msg]);
    }

    fn trace_in(dir: &Path, file: &str, line: usize) -> Result<Traced> {
        trace(dir, Path::new(file), line)
    }

    #[test]
    fn a_line_of_a_file_git_does_not_know_yet_is_not_committed() {
        let r = repo();
        let d = r.path();
        std::fs::write(d.join("a.rs"), "x\n").unwrap();
        commit(d, "first");
        std::fs::create_dir(d.join("src")).unwrap();
        std::fs::write(d.join("src/new.rs"), "one\ntwo\n").unwrap();
        let t = trace_in(d, "src/new.rs", 2).unwrap();
        assert_eq!(t.blame.sha, None);
        assert_eq!(t.blame.orig_path, "src/new.rs");
        assert_eq!((t.blame.line.as_str(), t.lines), ("two", 2..3));
        let err = trace_in(d, "src/new.rs", 3).err().unwrap().to_string();
        assert!(err.contains("inside the file"), "{err}");
        // Asked from a folder outside the repository, a committed line stays one.
        let name = d.file_name().unwrap().to_str().unwrap();
        let outside = trace_in(d.parent().unwrap(), &format!("{name}/a.rs"), 1);
        assert!(outside.is_err() || outside.unwrap().blame.sha.is_some());
    }

    #[test]
    fn blame_finds_the_commit_and_hunk() {
        let r = repo();
        let d = r.path();
        std::fs::create_dir(d.join("src")).unwrap();
        std::fs::write(d.join("src/a.rs"), "fn one() {}\n").unwrap();
        std::fs::write(d.join("other.rs"), "x\n").unwrap();
        commit(d, "first");
        // One commit touching two files; the second hunk adds three lines.
        std::fs::write(
            d.join("src/a.rs"),
            "fn one() {}\nfn two() {}\nfn three() {}\nfn four() {}\n",
        )
        .unwrap();
        std::fs::write(d.join("other.rs"), "x\ny\nz\n").unwrap();
        commit(d, "second");
        // A later insertion above shifts the line in HEAD, not in the commit.
        std::fs::write(
            d.join("src/a.rs"),
            "// header\nfn one() {}\nfn two() {}\nfn three() {}\nfn four() {}\n",
        )
        .unwrap();
        commit(d, "third");

        let t = trace_in(d, "src/a.rs", 4).unwrap();
        assert!(t.blame.sha.is_some());
        assert_eq!(t.blame.orig_path, "src/a.rs");
        assert_eq!(t.blame.orig_line, 3, "number in the blamed commit");
        assert_eq!(t.blame.author, "Ada");
        assert_eq!(t.lines, 2..5);
        let (kept, target) = kept_lines(&t.text, t.lines.clone(), t.blame.orig_line, &[]).unwrap();
        assert_eq!(kept, vec!["fn two() {}", "fn three() {}", "fn four() {}"]);
        assert_eq!(target, "fn three() {}");

        // From a subdirectory, with a path relative to it.
        let t = trace_in(&d.join("src"), "a.rs", 1).unwrap();
        assert_eq!(t.blame.orig_path, "src/a.rs");
        assert_eq!(t.lines, 1..2);

        // Not committed yet: the target line alone, from the working file.
        std::fs::write(
            d.join("src/a.rs"),
            "// header\nfn one() {}\nfn new() {}\nfn two() {}\nfn three() {}\nfn four() {}\n",
        )
        .unwrap();
        let t = trace_in(d, "src/a.rs", 3).unwrap();
        assert!(t.blame.sha.is_none());
        assert_eq!(t.lines, 3..4);
        assert_eq!(
            kept_lines(&t.text, t.lines.clone(), 3, &[]).unwrap().1,
            "fn new() {}"
        );

        assert!(trace_in(d, "src/a.rs", 99).is_err());
    }

    #[test]
    fn only_hashes_leave_and_secret_lines_never_do() {
        let r = repo();
        let d = r.path();
        std::fs::write(d.join("conf.rs"), "fn base() -> u32 { 1 }\n").unwrap();
        commit(d, "base");
        git_in(
            d,
            &[
                "remote",
                "add",
                "origin",
                "https://example.com/acme/conf.git",
            ],
        );
        git_in(
            d,
            &["remote", "add", "mirror", "/Users/ada/mirrors/conf.git"],
        );
        let secret = "ghp_aB3dE5fG7hJ9kL2mN4pQ6rS8tU0vW1xY2zA4";
        std::fs::write(
            d.join("conf.rs"),
            format!(
                "fn base() -> u32 {{ 1 }}\nfn retry_budget() -> u32 {{ 7 }}\nconst TOKEN: &str = \"{secret}\";\nfn backoff_ms() -> u64 {{ 250 }}\n}}\n"
            ),
        )
        .unwrap();
        commit(d, "add");
        let t = trace(d, Path::new("conf.rs"), 2).unwrap();
        let req = request(&t).unwrap();
        let body = serde_json::to_string(&req).unwrap();
        for leak in [
            "retry_budget",
            "backoff",
            "conf.rs",
            secret,
            "TOKEN",
            "ghp_",
        ] {
            assert!(!body.contains(leak), "{leak} in {body}");
        }
        let secret_line = format!("const TOKEN: &str = \"{secret}\";");
        assert!(!req.hashes.contains(&line_hash(&secret_line).unwrap()));
        assert!(req
            .hashes
            .contains(&line_hash("fn backoff_ms() -> u64 { 250 }").unwrap()));
        assert_eq!(
            req.target,
            line_hash("fn retry_budget() -> u32 { 7 }").unwrap()
        );
        assert!(req.commit_time.is_some());
        assert_eq!(req.path_hash, path_hash("conf.rs"));
        assert_eq!(req.root_hash, root_hash(&t.root.to_string_lossy()));
        // Numbers, plus the fingerprint uploads already send (every remote):
        // no code, and not the checkout's path.
        // Git for Windows reports the local mirror as `C:/Users/...`.
        assert_eq!(req.remotes.len(), 2);
        assert!(req.remotes[0].ends_with("/Users/ada/mirrors/conf.git"));
        assert_eq!(req.remotes[1], "example.com/acme/conf");
        assert!(!body.contains(&*d.to_string_lossy()));
        let v: Value = serde_json::from_str(&body).unwrap();
        for (k, val) in v.as_object().unwrap() {
            let numeric = val.is_number()
                || val.is_null()
                || val
                    .as_array()
                    .is_some_and(|a| a.iter().all(Value::is_number));
            assert!(
                numeric || k == "root_commit" || k == "remotes",
                "{k}: {val}"
            );
        }
        // The secret line itself, and a line too short to mean anything.
        assert_eq!(
            request(&trace(d, Path::new("conf.rs"), 3).unwrap()).unwrap_err(),
            Untraced::Sensitive
        );
        assert_eq!(
            request(&trace(d, Path::new("conf.rs"), 5).unwrap()).unwrap_err(),
            Untraced::Generic
        );
        // A secrets file sends nothing, whatever the line.
        std::fs::write(d.join(".env"), "DATABASE_HOST=db.internal.example\n").unwrap();
        commit(d, "env");
        assert_eq!(
            request(&trace(d, Path::new(".env"), 1).unwrap()).unwrap_err(),
            Untraced::Sensitive
        );
    }

    fn hit(id: &str, target: bool, matched: usize) -> WhyHit {
        serde_json::from_value(serde_json::json!({
            "session_id": id, "source": "claude", "title": "pick the queue",
            "project": "wend", "last_ts": 1_764_000_000_000i64, "target": target,
            "qualified": true, "before_commit": true, "distance_ms": 1000,
            "matched": matched, "line_no": 12, "ts": 1_764_000_000_000i64,
            "file": "src/q.rs", "ask": "use redis streams for the queue",
            "ask_line": 10, "context": null, "before": "Streams keep order per key."
        }))
        .unwrap()
    }

    fn found(id: &str, target: bool, matched: usize, member: Option<&str>) -> Found {
        Found {
            hit: hit(id, target, matched),
            from: if member.is_some() {
                "teammate"
            } else {
                "local"
            },
            member: member.map(str::to_string),
            team: member.map(|_| "core".to_string()),
            team_id: None,
            subagent: None,
            likely: false,
            confirmed: false,
        }
    }

    #[test]
    fn sources_merge_in_one_order_a_session_once() {
        let merged = merge(
            vec![
                found("touch", false, 9, None),
                found("writer", true, 1, Some("alice@x.io")),
                found("writer", true, 1, None),
            ],
            2,
        );
        let ids: Vec<&str> = merged.iter().map(|f| f.hit.session_id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["writer", "touch"],
            "a target match beats more overlap"
        );
    }

    #[test]
    fn a_command_outranks_only_an_edit_that_cannot_be_the_writer() {
        let mut command = found("command", true, 2, None);
        command.likely = true;
        let mut later = found("later", true, 9, None);
        later.hit.before_commit = false;
        let mut elsewhere = found("elsewhere", true, 9, None);
        elsewhere.hit.qualified = false;
        let edit = found("edit", true, 1, None);
        let ids: Vec<String> = merge(vec![later, elsewhere, command, edit], 2)
            .into_iter()
            .map(|f| f.hit.session_id)
            .collect();
        assert_eq!(ids, ["edit", "command", "elsewhere", "later"]);
    }

    #[test]
    fn a_common_line_in_another_repository_is_no_trace() {
        let mut elsewhere = found("elsewhere", false, 3, None);
        elsewhere.hit.qualified = false;
        let mut copy = found("copy", true, 3, None);
        copy.hit.qualified = false;
        let merged = merge(vec![elsewhere, copy, found("touch", false, 1, None)], 2);
        let ids: Vec<&str> = merged.iter().map(|f| f.hit.session_id.as_str()).collect();
        assert_eq!(ids, vec!["copy", "touch"]);
    }

    #[test]
    fn each_outcome_reads_plainly() {
        let b = Blame {
            sha: Some("abcdef1234567890".into()),
            orig_line: 3,
            orig_path: "src/q.rs".into(),
            prev_path: None,
            author: "Ada".into(),
            author_time: 1_764_000_000,
            committer_time: 1_764_000_000,
            line: String::new(),
        };
        let t = "src/q.rs:3";
        let text = |u: Option<&Untraced>, hits: &[Found]| {
            report_text(t, &b, u, hits, Some("bob@x.io")).join("\n")
        };
        assert!(text(Some(&Untraced::Sensitive), &[]).contains("looks sensitive"));
        assert!(text(Some(&Untraced::Generic), &[]).contains("too short or generic"));
        let none = text(None, &[]);
        assert!(
            none.starts_with("no session you can see in wend wrote this line")
                && none.contains("Ada"),
            "{none}"
        );
        let written = text(
            None,
            &merge(
                vec![
                    found("s1", true, 3, Some("alice@x.io")),
                    found("s2", false, 2, Some("bob@x.io")),
                ],
                2,
            ),
        );
        assert!(
            written.starts_with("written in session s1 (alice@x.io,"),
            "{written}"
        );
        assert!(
            written.contains("asked: use redis streams")
                && written.contains("before the edit: Streams keep order")
        );
        assert!(written.contains("wend show s1 --team core --member alice@x.io"));
        // A hostile team name never reaches the line (its id does), and a
        // hostile email is one quoted word.
        let mut odd = found("s1", true, 3, Some("a$(touch canary)@x.io"));
        odd.team = Some("x$(touch canary)'\"".into());
        odd.team_id = Some("7".into());
        assert_eq!(
            show_cmd(&odd),
            "wend show s1 --team 7 --member 'a$(touch canary)@x.io'"
        );
        assert!(
            written.contains("s2 (you,"),
            "the caller's own share reads as you: {written}"
        );
        let touched = text(None, &[found("s3", false, 2, None)]);
        assert!(
            touched.starts_with("touched this commit, not this exact line"),
            "{touched}"
        );
        assert!(text(Some(&Untraced::Binary), &[]).contains("binary file"));
        // A target match outside this repository, or after the commit, is a
        // candidate, never "written in".
        let mut other_repo = found("s4", true, 3, Some("alice@x.io"));
        other_repo.hit.qualified = false;
        let mut later = found("s5", true, 3, None);
        later.hit.before_commit = false;
        let unconfirmed = text(None, &merge(vec![other_repo, later], 2));
        assert!(
            unconfirmed.starts_with("no confirmed writer; candidates:")
                && !unconfirmed.contains("written in")
                && unconfirmed.contains("not confirmed for this repository or commit"),
            "{unconfirmed}"
        );
        let j = report_json(
            t,
            &b,
            None,
            &merge(vec![found("s1", true, 3, Some("alice@x.io"))], 2),
        );
        assert_eq!(j["hits"][0]["from"], "teammate");
        assert_eq!(j["hits"][0]["target"], true);
        assert_eq!(j["hits"][0]["confirmed"], true);
        assert_eq!(j["sensitive"], false);
    }

    #[test]
    fn quoted_paths_are_decoded() {
        assert_eq!(unquote(r#""caf\303\251 \"q\".rs""#), "café \"q\".rs");
        assert_eq!(unquote("plain/path.rs"), "plain/path.rs");
        let out = "abc123 7 9 1\nauthor Ada\nprevious def456 \"old \\\\ name.rs\"\nfilename \"a\\tb.rs\"\n\tcode\n";
        let b = parse_blame(out).unwrap();
        assert_eq!(b.orig_path, "a\tb.rs");
        assert_eq!(b.prev_path.as_deref(), Some("old \\ name.rs"));
    }

    #[test]
    fn a_line_that_stood_there_before_needs_one_more_beside_it() {
        let dir = repo();
        let d = dir.path();
        let (old, new) = ("let total = price * count;", "let taxed = total * rate;");
        std::fs::write(d.join("a.rs"), format!("{old}\n")).unwrap();
        commit(d, "one");
        std::fs::write(d.join("a.rs"), format!("{old}\n{new}\n")).unwrap();
        commit(d, "two");
        let t = trace_in(d, "a.rs", 2).unwrap();
        let (old, new) = (line_hash(old).unwrap(), line_hash(new).unwrap());
        assert_eq!(lines_needed(&[new], new, &t), 1);
        assert_eq!(lines_needed(&[old, new], old, &t), 2);
    }

    #[test]
    fn a_lone_common_line_confirms_nothing() {
        // Wrote only the target's text (elsewhere in the file): a candidate.
        let lone = merge(vec![found("lone", true, 1, None)], 2);
        assert!(lone[0].hit.target && !lone[0].confirmed);
        // The real writer of the hunk matched more of it.
        let writer = merge(vec![found("writer", true, 3, None)], 2);
        assert!(writer[0].confirmed);
        // A one-line hunk keeps the old rule.
        let single = merge(vec![found("single", true, 1, None)], 1);
        assert!(single[0].confirmed);
    }

    #[test]
    fn team_needs_a_login() {
        let e = check_scope(Some("core"), false).unwrap_err().to_string();
        assert_eq!(e, "--team needs wend cloud; run wend login first");
        assert!(check_scope(Some("core"), true).is_ok());
        assert!(check_scope(None, false).is_ok());
    }

    #[test]
    fn renames_quotes_binaries_and_merged_hunks() {
        let r = repo();
        let d = r.path();
        // A user setting that would merge nearby hunks into one.
        git_in(d, &["config", "diff.interHunkContext", "10"]);
        let body: String = (1..=32)
            .map(|i| format!("fn function_number_{i}() -> u32 {{ {i} }}\n"))
            .collect();
        std::fs::write(d.join("old.rs"), &body).unwrap();
        std::fs::write(d.join("café.rs"), &body).unwrap();
        commit(d, "base");

        // Renamed and one line edited: that line, not a whole new file.
        git_in(d, &["mv", "old.rs", "new.rs"]);
        std::fs::write(d.join("new.rs"), body.replace("{ 20 }", "{ 2000 }")).unwrap();
        commit(d, "rename");
        let t = trace(d, Path::new("new.rs"), 20).unwrap();
        assert_eq!(t.blame.orig_path, "new.rs");
        assert_eq!(t.blame.prev_path.as_deref(), Some("old.rs"));
        assert_eq!(t.lines, 20..21, "one edited line");

        // Two edits four lines apart stay two hunks.
        std::fs::write(
            d.join("café.rs"),
            body.replace("{ 10 }", "{ 1000 }")
                .replace("{ 14 }", "{ 1400 }"),
        )
        .unwrap();
        commit(d, "two edits");
        let t = trace(d, Path::new("café.rs"), 14).unwrap();
        assert_eq!(t.blame.orig_path, "café.rs", "not C-quoted");
        assert_eq!(t.lines, 14..15);
        assert!(request(&t).is_ok());

        // A path with a quote in it.
        #[cfg(unix)]
        {
            std::fs::write(d.join("say \"hi\".rs"), &body).unwrap();
            commit(d, "quote");
            let t = trace(d, Path::new("say \"hi\".rs"), 3).unwrap();
            assert_eq!(t.blame.orig_path, "say \"hi\".rs");
            assert!(request(&t).is_ok());
        }

        // Binary content sends nothing.
        std::fs::write(
            d.join("blob.dat"),
            b"header line one\n\0\x01\x02 binary\nmore text here\n",
        )
        .unwrap();
        commit(d, "binary");
        let t = trace(d, Path::new("blob.dat"), 1).unwrap();
        assert_eq!(request(&t).unwrap_err(), Untraced::Binary);

        // Renamed to `.env` later: the current name alone makes it sensitive.
        git_in(d, &["mv", "new.rs", ".env"]);
        commit(d, "to env");
        let t = trace(d, Path::new(".env"), 20).unwrap();
        assert_eq!(t.blame.orig_path, "new.rs", "blamed under its old name");
        assert_eq!(request(&t).unwrap_err(), Untraced::Sensitive);
    }

    #[test]
    fn a_line_from_a_merge_commit_uses_the_first_parent_diff() {
        let r = repo();
        let d = r.path();
        std::fs::write(d.join("f.txt"), "base\n").unwrap();
        commit(d, "base");
        let main = git_in(d, &["rev-parse", "--abbrev-ref", "HEAD"]);
        let main = main.trim();
        git_in(d, &["checkout", "-q", "-b", "side"]);
        std::fs::write(d.join("f.txt"), "base\nside line\n").unwrap();
        commit(d, "side");
        git_in(d, &["checkout", "-q", main]);
        std::fs::write(d.join("g.txt"), "g\n").unwrap();
        commit(d, "main");
        git_in(d, &["merge", "-q", "--no-ff", "--no-commit", "side"]);
        // An evil merge: a line that exists in neither parent.
        std::fs::write(d.join("f.txt"), "base\nside line\nmerge only\n").unwrap();
        commit(d, "merge");
        let t = trace_in(d, "f.txt", 3).unwrap();
        let sha = t.blame.sha.clone().unwrap();
        let parents = git_in(d, &["rev-list", "--parents", "-n", "1", &sha]);
        assert_eq!(parents.split_whitespace().count(), 3, "blamed on the merge");
        assert_eq!(
            t.lines,
            2..4,
            "the merge's own diff against its first parent"
        );
    }
}
