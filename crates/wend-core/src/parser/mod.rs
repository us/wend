//! Transcript parsing: read a `.jsonl` file into ordered [`Routed`] records,
//! tolerating corrupt/truncated lines.

pub mod codex;
pub(crate) mod content;
pub(crate) mod routing;

use crate::error::Result;
use crate::model::Routed;
use std::io::{BufRead, BufReader};
use std::path::Path;

/// A line that could not be parsed and was skipped (corrupt/truncated/unreadable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedLine {
    pub line_no: usize,
    pub reason: String,
}

/// The parsed contents of one `.jsonl` transcript file, in line order.
#[derive(Debug, Default)]
pub struct ParsedFile {
    /// `(line_no, record)` in file order. File order is chronological for our
    /// purposes (verified: boundary timestamps are monotonic by line).
    pub records: Vec<(usize, Routed)>,
    /// Lines that failed to parse and were skipped, with their reason.
    pub skipped: Vec<SkippedLine>,
    /// Reading stopped before the end of the file (a damaged `.gz`, an I/O
    /// error), so `records` is only a part of it.
    pub cut_off: bool,
}

impl ParsedFile {
    /// Number of lines skipped due to parse/read errors.
    pub fn skipped_count(&self) -> usize {
        self.skipped.len()
    }
}

/// Parse a transcript file at `path`. Only a failure to *open* the file is an
/// error; corrupt lines inside are skipped and recorded in [`ParsedFile::skipped`].
pub fn parse_file(path: &Path) -> Result<ParsedFile> {
    Ok(parse_reader(open_transcript(path)?))
}

/// A Claude Code transcript's text, decompressed when the name ends in `.gz`.
pub(crate) fn open_transcript(path: &Path) -> std::io::Result<Box<dyn BufRead>> {
    let file = std::fs::File::open(path)?;
    Ok(if path.extension().is_some_and(|e| e == "gz") {
        Box::new(BufReader::new(flate2::read::MultiGzDecoder::new(file)))
    } else {
        Box::new(BufReader::new(file))
    })
}

/// Parse from any buffered reader (used by tests with in-memory data). Infallible:
/// unreadable/corrupt lines are recorded in [`ParsedFile::skipped`], not returned.
pub fn parse_reader<R: BufRead>(reader: R) -> ParsedFile {
    let mut out = ParsedFile::default();
    for (idx, line) in reader.lines().enumerate() {
        let line_no = idx + 1;
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(line_no, error = %e, "unreadable line, skipping");
                out.skipped.push(SkippedLine {
                    line_no,
                    reason: e.to_string(),
                });
                // Only a bad UTF-8 line is consumed; any other read error
                // would repeat on every call.
                if e.kind() != std::io::ErrorKind::InvalidData {
                    out.cut_off = true;
                    break;
                }
                continue;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        match json_line(&line) {
            Ok(value) => out.records.push((line_no, routing::route(&value, line_no))),
            Err(e) => {
                tracing::warn!(line_no, error = %e, "corrupt json line, skipping");
                out.skipped.push(SkippedLine {
                    line_no,
                    reason: e.to_string(),
                });
            }
        }
    }
    out
}

/// One JSON record as an agent wrote it. JavaScript writes a text cut inside an
/// emoji with half of its `\uXXXX` pair, which serde refuses: that half becomes
/// U+FFFD, the rest of the record is read.
pub(crate) fn json_line(line: &str) -> serde_json::Result<serde_json::Value> {
    serde_json::from_str(line).or_else(|e| match whole_pairs(line) {
        Some(fixed) => serde_json::from_str(&fixed),
        None => Err(e),
    })
}

/// `line` with each unpaired surrogate escape replaced; `None` without one.
fn whole_pairs(line: &str) -> Option<String> {
    let unit = |at: usize| {
        let hex = line.get(at..at + 6)?.strip_prefix("\\u")?;
        u16::from_str_radix(hex, 16).ok()
    };
    let (mut out, mut from, mut at) = (String::new(), 0, 0);
    while let Some(i) = line[at..].find('\\') {
        at += i;
        at += match (unit(at), unit(at + 6)) {
            (Some(0xD800..=0xDBFF), Some(0xDC00..=0xDFFF)) => 12,
            (Some(0xD800..=0xDFFF), _) => {
                out += &line[from..at];
                out += "\\ufffd";
                from = at + 6;
                6
            }
            // Any other escape: the character after the backslash goes with it.
            _ => 1 + line[at + 1..].chars().next().map_or(0, char::len_utf8),
        };
    }
    (from > 0).then(|| out + &line[from..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Routed;
    use std::io::Cursor;

    #[test]
    fn half_an_emoji_does_not_cost_the_message() {
        // What JavaScript writes for a text cut inside an emoji.
        let line = r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"zebra \ud83d and \ude00, whole \ud83d\ude00, written \\ud83d"}}"#;
        let parsed = parse_reader(Cursor::new(line));
        assert_eq!(parsed.skipped_count(), 0);
        let v = json_line(line).unwrap();
        assert_eq!(
            v["message"]["content"],
            "zebra \u{fffd} and \u{fffd}, whole \u{1f600}, written \\ud83d"
        );
    }

    #[test]
    fn tolerates_corrupt_and_blank_lines() {
        let data = "\
{\"type\":\"user\",\"uuid\":\"u1\",\"parentUuid\":null,\"message\":{\"role\":\"user\",\"content\":\"hi\"}}

{ this is not valid json
{\"type\":\"assistant\",\"uuid\":\"a1\",\"parentUuid\":\"u1\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"hello\"}]}}
";
        let parsed = parse_reader(Cursor::new(data));
        assert_eq!(parsed.skipped_count(), 1, "one corrupt line skipped");
        assert_eq!(parsed.skipped[0].line_no, 3, "the corrupt line is line 3");
        assert_eq!(parsed.records.len(), 2, "two valid records kept");
        assert!(matches!(parsed.records[0].1, Routed::Message(_)));
        // line numbers preserved across the blank + corrupt lines
        assert_eq!(parsed.records[0].0, 1);
        assert_eq!(parsed.records[1].0, 4);
    }
}
