//! A fake wend cloud for tests that run the real binary.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

/// One request as the fake server saw it: request line, headers, body.
#[derive(Clone, Debug)]
pub struct Seen {
    pub line: String,
    pub headers: String,
    pub body: String,
    /// The body's bytes as sent.
    pub raw: Vec<u8>,
}

/// Answers by request line prefix (a reply `"409 {...}"` sets the status);
/// records every request. `{hash}` in a reply is the hash of the last upload,
/// empty before one.
pub fn fake_server(replies: Vec<(&'static str, String)>) -> (String, Arc<Mutex<Vec<Seen>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let (mut first, mut headers, mut len) = (String::new(), String::new(), 0usize);
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
                if first.is_empty() {
                    first = line.clone();
                } else {
                    headers.push_str(&line.to_ascii_lowercase());
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                if line == "\r\n" {
                    break;
                }
                line.clear();
            }
            let mut body = vec![0; len];
            let _ = reader.read_exact(&mut body);
            log.lock().unwrap().push(Seen {
                line: first.clone(),
                headers,
                body: String::from_utf8_lossy(&body).into_owned(),
                raw: body,
            });
            let reply = replies
                .iter()
                .find(|(prefix, _)| first.starts_with(prefix))
                .map_or("{}".to_string(), |(_, r)| r.clone());
            let hash = {
                let log = log.lock().unwrap();
                let sent = log.iter().rev().filter_map(|s| {
                    let rest = s.headers.split_once("x-wend-hash: ")?.1;
                    rest.lines().next().map(|h| h.trim().to_string())
                });
                sent.take(1).next().unwrap_or_default()
            };
            let reply = reply.replace("{hash}", &hash);
            let (status, reply) = match reply.split_once(' ') {
                Some((code, body)) if code.len() == 3 && code.parse::<u16>().is_ok() => {
                    (code.to_string(), body.to_string())
                }
                _ => ("200".to_string(), reply),
            };
            let _ = write!(
                reader.get_mut(),
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    (url, seen)
}

/// Writes a program for a test to run. Another process writes it: a file this
/// one has open for writing is passed to whatever the tests beside it start
/// at that moment, and Linux does not run a file that is being written.
#[cfg(unix)]
pub fn script(path: &std::path::Path, text: &str) {
    let done = std::process::Command::new("/bin/sh")
        .args(["-c", "printf %s \"$1\" >\"$0\" && chmod 755 \"$0\""])
        .arg(path)
        .arg(text)
        .status()
        .unwrap();
    assert!(done.success(), "{}", path.display());
}
