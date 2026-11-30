//! A fake wend cloud for tests that run the real binary.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

/// One request as the fake server saw it: request line, headers, body.
#[derive(Clone, Debug)]
pub struct Seen {
    pub line: String,
    pub headers: String,
    pub body: String,
}

/// Answers by request line prefix (a reply `"409 {...}"` sets the status);
/// records every request.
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
            });
            let reply = replies
                .iter()
                .find(|(prefix, _)| first.starts_with(prefix))
                .map_or("{}".to_string(), |(_, r)| r.clone());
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

/// A server that accepts connections and answers nothing for `delay`.
pub fn slow_server(delay: std::time::Duration) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                drop(stream);
            });
        }
    });
    url
}
