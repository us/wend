//! Render stored content blocks into a readable terminal transcript.

use wend_core::model::Block;

/// Render a message's blocks into a human-readable string (trailing newline per block).
pub fn render_blocks(blocks: &[Block]) -> String {
    let mut out = String::new();
    for b in blocks {
        render_block(b, &mut out);
    }
    out
}

fn render_block(b: &Block, out: &mut String) {
    match b {
        Block::Text { text } => {
            out.push_str(text.trim_end());
            out.push('\n');
        }
        Block::Thinking { text } => {
            let t = truncate(text, 200);
            if !t.is_empty() {
                out.push_str("  💭 ");
                out.push_str(&t);
                out.push('\n');
            }
        }
        Block::ToolUse { name, input, .. } => {
            out.push_str(&format!("  → {name}({})\n", summarize_input(input)));
        }
        Block::ToolResult {
            is_error, content, ..
        } => {
            out.push_str(if *is_error {
                "  ← [error]\n"
            } else {
                "  ← [result]\n"
            });
            for c in content {
                let mut inner = String::new();
                render_block(c, &mut inner);
                for line in inner.lines() {
                    out.push_str("    ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
        Block::Image {
            media_type,
            byte_len,
        } => {
            out.push_str(&format!("  [image {media_type} ~{byte_len}B]\n"));
        }
        Block::ToolReference { tool_name } => {
            out.push_str(&format!("  [tool: {tool_name}]\n"));
        }
    }
}

fn summarize_input(input: &serde_json::Value) -> String {
    match input {
        serde_json::Value::Null => String::new(),
        other => truncate(&other.to_string(), 120),
    }
}

fn truncate(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max).collect();
        format!("{cut}…")
    }
}

/// `text` after `start`, wrapped between words at 80 columns with `indent`
/// spaces before every further line. A word is never cut.
pub fn wrap(start: &str, indent: usize, text: &str) -> String {
    let mut out = start.to_string();
    let mut column = start.chars().count();
    for (i, word) in text.split_whitespace().enumerate() {
        let len = word.chars().count();
        if i > 0 && column + 1 + len > 80 {
            out.push('\n');
            out.push_str(&" ".repeat(indent));
            column = indent;
        } else if i > 0 {
            out.push(' ');
            column += 1;
        }
        out.push_str(word);
        column += len;
    }
    out
}

/// Make text from wend cloud safe to print: ESC and every other C0 control
/// except newline and tab, C1 controls, and bidi controls (U+202A to U+202E,
/// U+2066 to U+2069) become U+FFFD, so a transcript cannot drive the
/// terminal or reorder what is shown.
pub fn safe(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            '\u{0}'..='\u{1f}'
            | '\u{80}'..='\u{9f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => '\u{fffd}',
            _ => c,
        })
        .collect()
}

/// Quote `s` for a command line printed for the user to copy: PowerShell
/// (the default shell) on Windows, a POSIX shell elsewhere.
pub fn shell_quote(s: &str) -> String {
    quote_for(s, cfg!(windows))
}

/// It stays bare only when every character is plainly inert; anything else
/// (spaces, `$`, backticks, quotes, `;`, `&`, `,`, globs, `~`, a leading
/// `@`, non-ASCII) is single-quoted, so a team name, email, path or id
/// never runs as code. POSIX writes `'` as `'\''`; PowerShell doubles it,
/// and also the curly single quotes it treats the same way.
fn quote_for(s: &str, powershell: bool) -> String {
    let inert = !s.is_empty()
        && !s.starts_with('@')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./:@+".contains(c));
    if inert {
        return s.to_string();
    }
    let mut out = String::from("'");
    for c in s.chars() {
        match c {
            '\'' if !powershell => out.push_str(r"'\''"),
            '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' if powershell => {
                out.push(c);
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod quote_tests {
    use super::{quote_for, shell_quote};

    // Harmless payloads only: the shell test runs them if quoting breaks.
    const HOSTILE: &[&str] = &[
        "x$(touch canary)'\"",
        "a`touch canary`@x.io",
        "it's; touch canary && echo $HOME | cat > canary",
        "*",
        "~root",
        "",
        "!!",
        "line\nbreak",
    ];

    #[test]
    fn plain_values_stay_bare_and_the_rest_is_quoted() {
        assert_eq!(shell_quote("core"), "core");
        assert_eq!(shell_quote("ada@x.io"), "ada@x.io");
        assert_eq!(shell_quote("/w/proj-1/sub_2"), "/w/proj-1/sub_2");
        assert_eq!(shell_quote("7242d5ee-3e5c"), "7242d5ee-3e5c");
        assert_eq!(quote_for("x$(touch p)'\"", false), r#"'x$(touch p)'\''"'"#);
        assert_eq!(shell_quote("a,b"), "'a,b'");
        assert_eq!(shell_quote("@x"), "'@x'");
        for h in HOSTILE {
            assert!(shell_quote(h).starts_with('\''), "{h}");
        }
    }

    #[test]
    fn powershell_doubles_every_single_quote_it_knows() {
        assert_eq!(quote_for("core", true), "core");
        assert_eq!(quote_for("x$(touch p)'\"", true), r#"'x$(touch p)''"'"#);
        assert_eq!(
            quote_for("a\u{2019}; touch p", true),
            "'a\u{2019}\u{2019}; touch p'"
        );
        assert_eq!(quote_for("it's", false), r"'it'\''s'");
        assert_eq!(quote_for("a`b $c", true), "'a`b $c'");
    }

    /// The real shell reads every quoted value back as the same single
    /// argument, and nothing in it runs (no canary file appears).
    #[cfg(unix)]
    #[test]
    fn a_shell_reads_the_quoted_value_back_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        for h in HOSTILE {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("printf %s {}", shell_quote(h)))
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), *h, "{h}");
        }
        assert!(!dir.path().join("canary").exists());
    }
}

#[cfg(test)]
mod wrap_tests {
    use super::wrap;

    #[test]
    fn a_line_is_filled_to_80_columns_and_no_further() {
        let (a, b) = ("a".repeat(40), "b".repeat(37));
        let full = format!("- {a} {b}");
        assert_eq!(full.len(), 80);
        assert_eq!(wrap("- ", 4, &format!("{a} {b}")), full);
        assert_eq!(
            wrap("- ", 4, &format!("{a} {b}b")),
            format!("- {a}\n    {b}b")
        );
        // The indent counts on the lines after the first.
        let (c, d) = ("c".repeat(76), "d".repeat(75));
        assert_eq!(
            wrap("- ", 4, &format!("{c} {c} {d} d")),
            format!("- {c}\n    {c}\n    {d}\n    d")
        );
        // A word longer than a line is not cut.
        let long = "x".repeat(90);
        assert_eq!(wrap("- ", 4, &long), format!("- {long}"));
    }
}

#[cfg(test)]
mod safe_tests {
    use super::safe;

    #[test]
    fn controls_and_bidi_never_reach_the_terminal() {
        let evil = "a\u{1b}[31mred\u{7}\r\u{9b}2J\u{202e}txt.exe\u{2066}x\u{2069}\nok\tz";
        let out = safe(evil);
        for bad in [
            '\u{1b}', '\u{7}', '\r', '\u{9b}', '\u{202e}', '\u{2066}', '\u{2069}',
        ] {
            assert!(!out.contains(bad), "{bad:?} in {out:?}");
        }
        assert!(out.contains("\nok\tz"), "newline and tab stay");
        assert_eq!(safe("plain é 日本"), "plain é 日本");
    }
}
