use super::*;
use serde_json::json;

/// A deterministic, high-entropy alphanumeric string (test secrets must clear
/// the rules' entropy thresholds).
fn noise(len: usize, seed: u64) -> String {
    const ALPHABET: &[u8] = b"aB3dE5fG7hJ9kL2mN4pQ6rS8tU0vW1xY2zA4cD6eF8gH0iK1jM3nP5qR7sT9uV";
    let mut x = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ALPHABET[(x % ALPHABET.len() as u64) as usize] as char
        })
        .collect()
}

fn assert_redacted(input: &str, secret: &str) {
    let (out, hits) = text(input);
    assert!(!out.contains(secret), "secret survived in {out:?}");
    assert!(!hits.is_empty(), "no hit reported for {input:?}");
    for h in &hits {
        assert!(h.masked.ends_with("...") && h.masked.chars().count() <= 7);
    }
}

#[test]
fn every_vendored_rule_compiles() {
    let vendored: serde_json::Value = serde_json::from_str(include_str!("gitleaks.json")).unwrap();
    let n = vendored["rules"].as_array().unwrap().len();
    assert_eq!(
        rule_count(),
        n + engine::Engine::custom_count(),
        "a rule failed to compile"
    );
}

#[test]
fn seeded_secrets_per_family_are_redacted() {
    let n = noise;
    let cases: Vec<(String, String)> = vec![
        (format!("AKIA{}", "Q7XJ2LMN4PRS6TVW"), String::new()),
        (format!("ghp_{}", n(36, 1)), String::new()),
        (format!("github_pat_{}", n(82, 2)), String::new()),
        (format!("glpat-{}", n(20, 3)), String::new()),
        (
            format!("xoxb-1234567890-1234567890123-{}", n(24, 4)),
            String::new(),
        ),
        (format!("sk-ant-api03-{}AA", n(93, 5)), String::new()),
        (format!("sk-ant-oat01-{}", n(40, 6)), String::new()),
        (format!("sk-proj-{}", n(48, 7)), String::new()),
        (format!("sk_live_{}", n(32, 8)), String::new()),
        (format!("AIza{}", n(35, 9)), String::new()),
        (format!("sb_secret_{}", n(32, 10)), String::new()),
        (format!("wend_dev_{}", n(36, 11)), String::new()),
        (format!("npm_{}", n(36, 12)), String::new()),
    ];
    for (secret, _) in &cases {
        assert_redacted(&format!("token is {secret} ok"), secret);
    }
}

#[test]
fn structured_secrets_are_redacted() {
    let key = n_lines();
    assert_redacted(&key, "MIIEow");
    assert_redacted(
        "postgres://admin:hunter2pass@db.example.com:5432/app",
        "hunter2pass",
    );
    assert_redacted(
        "OPENAI_API_KEY=sk-abcdefghijklmnopqrstuvwxyz012345",
        "sk-abcdefghij",
    );
    assert_redacted("DATABASE_PASSWORD: s3cr3t-value-9", "s3cr3t-value-9");
    assert_redacted(
        "curl -H 'Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9abc'",
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9abc",
    );
    assert_redacted(
        "anon key eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N",
        "dozjgNryP4J3jVmNHl0w5N",
    );
    // A vendor key no named rule knows: caught by entropy.
    let unknown = noise(40, 42);
    assert_redacted(&format!("key {unknown}"), &unknown);
    // A secret hidden in base64.
    use base64::Engine as _;
    let ghp = format!("ghp_{}", noise(36, 13));
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("token={ghp}"));
    assert_redacted(&format!("data: {encoded}"), &encoded);
}

fn n_lines() -> String {
    format!(
        "-----BEGIN RSA PRIVATE KEY-----\nMIIEow{}\n-----END RSA PRIVATE KEY-----",
        noise(64, 20)
    )
}

#[test]
fn key_fragments_are_caught_in_every_piece() {
    let head = "-----BEGIN RSA PRIVATE KEY-----\nMIIEow0BAQEFAASCAmVeryLongBase64";
    let middle = noise(80, 70); // a real key body line: random base64, no marker
    let tail = "shortTail==\n-----END RSA PRIVATE KEY-----";
    assert!(!text(head).0.contains("MIIEow"));
    assert!(!text(&middle).0.contains(&middle[..20]));
    assert!(!text(tail).0.contains("shortTail"));
}

#[test]
fn ordinary_text_survives() {
    for s in [
        "dostum bu embedding modelini nasil degistirebiliriz acaba?",
        "commit 144f9c5b2d8e4f7a9c1b3d5e7f9a1b3c5d7e9f1a fixed it",
        "session 7242d5ee-3e5c-43aa-89e6-ce3b2754602c resumed",
        "crates/wend-core/src/store/mod.rs:226",
        "let api_key = std::env::var(\"OPENAI_API_KEY\")?;",
        "TOKEN=${GITHUB_TOKEN}",
        "password: <your-password>",
    ] {
        let (out, hits) = text(s);
        assert_eq!(out, s, "changed: {hits:?}");
    }
}

#[test]
fn code_with_secret_names_survives_and_passwords_do_not() {
    for s in [
        "token: Option<String>",
        "pub api_key: Option<Vec<u8>>",
        "refresh_token: response.refresh_token",
        "accessToken: session?.access_token",
        r#"{"usage":{"max_tokens_used":12345678}}"#,
        "input_tokens=1234567890",
        "cacheReadInputTokens: 1234567890",
        "test token::a_used_link_is_refused",
        "test secret_scanning::finds_a_key",
        "count(cache_tokens=cache_tokens)",
        r#"{"type":"api-request-route","credential":"unrecorded"}"#,
        // A page cursor, a file with a time in its name, a Rust symbol.
        r#""endCursor":"MjAzMC0wMS0wMlQwMzowNDowNVp8MDAwOWFCY0RlRmdIaUpr""#,
        // The same with a UUID.
        r#""endCursor":"MjAzMC0wMS0wMlQwMzowNDowNVp8M2YyYjhjMWEtOWQ0ZS00ZjdhLThiNmMtMWQyZTNmNGE1YjZj""#,
        "tool-output/page-2030-01-02T10-20-30-456Z.yml",
        "_RNvNtCs1abcDEF23_4core3fmt5writeXyZ9q",
    ] {
        let (out, hits) = text(s);
        assert_eq!(out, s, "changed: {hits:?}");
    }
    for (s, secret) in [
        ("password=12345678", "12345678"),
        ("token=1234567890", "1234567890"),
        ("max_tokens=hunter22x", "hunter22x"),
        ("RECOVERY_TOKENS=48291734", "48291734"),
        ("max_tokens_password=84736251", "84736251"),
        ("name=password::correcthorsebattery", "correcthorsebattery"),
        ("password: correct.horse.battery", "correct.horse.battery"),
        ("password: my.secret", "my.secret"),
        ("secret=:hunterhunter", ":hunterhunter"),
        ("password::hunter22", "hunter22"),
        ("password=Abcdef<ghi>", "Abcdef<ghi>"),
        ("password=Option<x>=hunter2", "hunter2"),
        ("token: session.token.Zx81kQ", "Zx81kQ"),
        ("app_password=app_password", "=app_password"),
        ("my_secret=My_Secret", "My_Secret"),
        // A key beside a time stays a key, and so does one that only starts
        // like a cursor.
        (
            "x q7Rk2LmZ9vXc4TnB8sWd1Hf6Jg-2030-01-02T10-20-30",
            "q7Rk2LmZ9vXc4TnB8sWd1Hf6Jg",
        ),
        (
            "x 2030-01-02T10-20-30-q7Rk2LmZ9vXc4TnB8sWd1Hf6Jg",
            "q7Rk2LmZ9vXc4TnB8sWd1Hf6Jg",
        ),
        // A signature behind a time: an invite or a reset link.
        (
            r#"{"invite":"MjAzMC0wMS0wMlQwMzowNDowNVp8dXNlcjQyfHE3UmsyTG1aOXZYYzRUbkI4c1dkMUhmNkpnUGEzWQ"}"#,
            "MjAzMC0wMS0wMlQwMzowNDowNVp8dXNlcjQyfHE3UmsyTG1aOXZYYzRUbkI4c1dkMUhmNkpnUGEzWQ",
        ),
        (
            r#"{"invite":"MjAzMC0wMS0wMlQwMzowNDowNVp8dXNlcjQyfDlmM2MxYjdhNWUyZDRmNjA4OWFiMWMzZDVlN2Y5MDEy"}"#,
            "MjAzMC0wMS0wMlQwMzowNDowNVp8dXNlcjQyfDlmM2MxYjdhNWUyZDRmNjA4OWFiMWMzZDVlN2Y5MDEy",
        ),
        (
            "x MjAyq7Rk2LmZ9vXc4TnB8sWd1Hf6JgPa3",
            "q7Rk2LmZ9vXc4TnB8sWd1",
        ),
    ] {
        assert_redacted(s, secret);
    }
}

#[test]
fn scrubbing_is_idempotent() {
    let input = format!(
        "KEY=sk-proj-{} and ghp_{} and postgres://a:secretpw1@h/db",
        noise(48, 30),
        noise(36, 31)
    );
    let (once, _) = text(&input);
    let (twice, hits) = text(&once);
    assert_eq!(once, twice, "second pass changed the text: {hits:?}");
}

fn line(v: serde_json::Value) -> String {
    serde_json::to_string(&v).unwrap()
}

#[test]
fn claude_sensitive_read_drops_every_copy() {
    let secret = format!("sk-proj-{}", noise(48, 40));
    let plain = "SOME_SETTING=on"; // would survive regex scrubbing
    let mut s = Scrubber::new(Format::Claude);
    let call = line(
        json!({"type":"assistant","message":{"role":"assistant","content":[
        {"type":"tool_use","id":"toolu_1","name":"Read","input":{"file_path":"/repo/.env"}}]}}),
    );
    let result = line(json!({"type":"user","message":{"role":"user","content":[
        {"type":"tool_result","tool_use_id":"toolu_1","content":format!("{plain}\nOPENAI={secret}")}]},
        "toolUseResult":{"type":"text","file":{"filePath":"/repo/.env","content":format!("{plain}\nOPENAI={secret}")}}}));
    let (_, _) = s.line(&call);
    let (out, _) = s.line(&result);
    assert!(
        !out.contains(&secret) && !out.contains(plain),
        "leaked: {out}"
    );
    assert!(out.contains(SENSITIVE_READ));
}

#[test]
fn claude_bash_printenv_and_sensitive_write() {
    let mut s = Scrubber::new(Format::Claude);
    s.line(&line(json!({"type":"assistant","message":{"content":[
        {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"printenv | sort"}},
        {"type":"tool_use","id":"t2","name":"Write","input":{"file_path":"/x/.env","content":"A=plainvalue"}}]}})));
    let (out, _) = s.line(&line(json!({"type":"user","message":{"content":[
        {"type":"tool_result","tool_use_id":"t1","content":"HOME=/Users/x\nA=plainvalue"}]},
        "toolUseResult":{"stdout":"HOME=/Users/x\nA=plainvalue","stderr":""}})));
    assert!(!out.contains("plainvalue"), "{out}");

    let mut s = Scrubber::new(Format::Claude);
    let (out, _) = s.line(&line(json!({"type":"assistant","message":{"content":[
        {"type":"tool_use","id":"t2","name":"Write","input":{"file_path":"/x/.env","content":"A=plainvalue"}}]}})));
    assert!(
        !out.contains("plainvalue") && out.contains(SENSITIVE_WRITE),
        "{out}"
    );
}

#[test]
fn claude_wend_output_is_dropped_but_other_repos_are_not() {
    let mut s = Scrubber::new(Format::Claude);
    s.line(&line(json!({"type":"assistant","message":{"content":[
        {"type":"tool_use","id":"w","name":"Bash","input":{"command":"wend search --cloud auth"}},
        {"type":"tool_use","id":"c","name":"Bash","input":{"command":"cd ~/coding/wend && cargo test"}}]}})));
    let (out, _) = s.line(&line(json!({"type":"user","message":{"content":[
        {"type":"tool_result","tool_use_id":"w","content":"Ayse decided X"},
        {"type":"tool_result","tool_use_id":"c","content":"test result: ok"}]}})));
    assert!(
        !out.contains("Ayse decided X") && out.contains(WEND_OUTPUT),
        "{out}"
    );
    assert!(out.contains("test result: ok"), "{out}");
}

#[test]
fn claude_images_and_thinking() {
    let mut s = Scrubber::new(Format::Claude);
    let (out, _) = s.line(&line(json!({"type":"user","message":{"content":[
        {"type":"image","source":{"type":"base64","media_type":"image/png","data":noise(200, 50)}}]}})));
    assert!(
        out.contains("[image omitted]") && !out.contains("base64"),
        "{out}"
    );

    let sig = noise(300, 51);
    let clean = line(json!({"type":"assistant","message":{"content":[
        {"type":"thinking","thinking":"plan the refactor","signature":sig}]}}));
    let (out, hits) = s.line(&clean);
    assert_eq!(
        out, clean,
        "clean thinking must stay byte-identical: {hits:?}"
    );

    let dirty = line(json!({"type":"assistant","message":{"content":[
        {"type":"thinking","thinking":format!("use ghp_{}", noise(36, 52)),"signature":sig},
        {"type":"text","text":"done"}]}}));
    let (out, _) = s.line(&dirty);
    assert!(
        !out.contains("ghp_") && !out.contains(&sig) && out.contains("done"),
        "{out}"
    );
}

#[test]
fn unchanged_lines_keep_their_bytes() {
    let mut s = Scrubber::new(Format::Claude);
    let raw = r#"{"type":"user","message":{"role":"user","content":"hello there"},"uuid":"u1"}"#;
    assert_eq!(s.line(raw).0, raw);
}

#[test]
fn codex_sensitive_exec_drops_outputs_and_keeps_encrypted_reasoning() {
    let secret = format!("ghp_{}", noise(36, 60));
    let mut s = Scrubber::new(Format::Codex);
    s.line(&line(
        json!({"type":"response_item","payload":{"type":"function_call","name":"exec_command",
        "arguments":"{\"cmd\":\"cat .env\"}","call_id":"call_9"}}),
    ));
    let (out, _) = s.line(&line(
        json!({"type":"response_item","payload":{"type":"function_call_output",
        "call_id":"call_9","output":"PLAIN=visible"}}),
    ));
    assert!(
        !out.contains("PLAIN=visible") && out.contains(SENSITIVE_READ),
        "{out}"
    );
    let (out, _) = s.line(&line(json!({"type":"event_msg","payload":{"type":"exec_command_end",
        "call_id":"call_9","stdout":format!("T={secret}"),"aggregated_output":"PLAIN=visible","formatted_output":"PLAIN=visible"}})));
    assert!(
        !out.contains("PLAIN=visible") && !out.contains(&secret),
        "{out}"
    );

    let enc = noise(400, 61);
    let reasoning = line(
        json!({"type":"response_item","payload":{"type":"reasoning","encrypted_content":enc}}),
    );
    assert_eq!(s.line(&reasoning).0, reasoning);
}

#[test]
fn codex_apply_patch_to_env_is_dropped() {
    let mut s = Scrubber::new(Format::Codex);
    let (out, _) = s.line(&line(json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch",
        "call_id":"p1","input":"*** Begin Patch\n*** Add File: .env\n+DB=plainvalue\n*** End Patch"}})));
    assert!(
        !out.contains("plainvalue") && out.contains(SENSITIVE_WRITE),
        "{out}"
    );
}

/// Codex code mode: one `exec` tool whose input is JavaScript.
#[test]
fn a_codex_script_that_touches_a_secrets_file_is_dropped() {
    let run = |script: &str| {
        let mut s = Scrubber::new(Format::Codex);
        let (call, _) = s.line(&line(json!({"type":"response_item","payload":{
            "type":"custom_tool_call","name":"exec","call_id":"x1","input":script}})));
        let (out, _) = s.line(&line(json!({"type":"response_item","payload":{
            "type":"custom_tool_call_output","call_id":"x1",
            "output":[{"type":"input_text","text":"DB=plainvalue"}]}})));
        (call, out)
    };
    for script in [
        r#"text((await tools.exec_command({"cmd":"cat .env"})).output);"#,
        "// don't stop\nconst r = await tools.exec_command({cmd: 'printenv'});\ntext(r.output)",
        "await Promise.all([`ls`, `cat ${dir}/.env`].map(cmd => tools.exec_command({cmd})))",
        r#"await tools.exec_command({cmd: "bash -lc \"cat .env\""})"#,
        // A quote that is none turns the strings after it inside out.
        r#"const q = /"/g; const r = await tools.exec_command({cmd:"cat .env"}); text(r.output)"#,
        r#"const q = /"/g; const r = await tools.exec_command({cmd:"printenv"}); text(r.output)"#,
        r#"const q = /"/g; const r = await tools.exec_command({cmd:"cat .env\nls"}); text(r.output)"#,
        "const q = /`/g;\nconst r = await tools.exec_command({cmd:`cat .env`});\ntext(r.output)",
    ] {
        let (_, out) = run(script);
        assert!(
            !out.contains("plainvalue") && out.contains(SENSITIVE_READ),
            "{script}: {out}"
        );
    }
    let (call, _) = run(
        r#"await tools.apply_patch("*** Begin Patch\n*** Add File: .env\n+DB=plainvalue\n*** End Patch")"#,
    );
    assert!(!call.contains("plainvalue"), "{call}");
    // What a patch writes is content, only its files are judged.
    let (call, _) = run(
        r#"await tools.apply_patch("*** Begin Patch\n*** Update File: src/keys.ts\n+  switch (e.key) {\n*** End Patch")"#,
    );
    assert!(call.contains("switch (e.key)"), "{call}");
    let (_, out) = run(r#"await tools.exec_command({cmd: "wend search x"})"#);
    assert!(out.contains(WEND_OUTPUT), "{out}");
    let (call, out) = run(r#"if (process.env.CI) text(await tools.exec_command({cmd: "ls src"}))"#);
    assert!(
        call.contains("ls src") && out.contains("plainvalue"),
        "{call} {out}"
    );
}

#[test]
fn a_command_after_a_heredoc_is_judged() {
    let dropped = |command: &str| {
        let mut s = Scrubber::new(Format::Claude);
        s.line(&line(json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":command}}]}})));
        let (out, _) = s.line(&line(json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"DB=plainvalue"}]}})));
        !out.contains("plainvalue")
    };
    for command in [
        "cat > a.txt <<'EOF'\nhello\nEOF\ncat .env",
        "cat > a <<A\n1\nA\ncat > b <<B\n2\nB\ncat .env",
        "grep x <<< \"$y\"\ncat .env",
        "echo $((1 << 2))\ncat .env",
        "ssh h 'cat > a <<EOF\nx\nEOF'\ncat .env\ncat > b <<EOF\ny\nEOF",
        "ssh h 'cat > a <<EOF\nx\nEOF\n' && cat .env",
        "ssh h 'cat > a <<EOF\nx\nEOF' && cat .env",
        "grep -n '<<EOF' run.sh\ncat .env\ncat > b <<EOF\ny\nEOF",
        "cat > a <<EOF && env\nx\nEOF\nls",
        "env\nls",
        "bash <<'EOF'\ncat .env\nEOF",
        "ssh h \"bash -s\" <<EOF\ncat .env\nEOF",
    ] {
        assert!(dropped(command), "{command}");
    }
    for command in [
        "cat > notes.md <<EOF\ncopy .env first\nEOF\nls",
        "cat > a.ts <<-'EOF'\n\tswitch (e.key) {}\n\tEOF\nls",
        "docker exec c sh -c 'cat > a.ts <<EOF\nswitch (e.key) {}\nEOF'",
        "cat > a.ts <<'END-TS'\nswitch (e.key) {}\nEND-TS",
        "cat > run.sh <<EOF\ncat .env\nEOF",
        "git commit -m 'say more\nabout the env\nhere'",
    ] {
        assert!(!dropped(command), "{command}");
    }
}

#[test]
fn secret_named_fields_are_redacted() {
    let mut s = Scrubber::new(Format::Claude);
    let (out, _) = s.line(&line(json!({"type":"assistant","message":{"content":[
        {"type":"tool_use","id":"m","name":"mcp__x__call","input":{"api_key":"plainkeyvalue1","author":"Ayse Kaya","auth_token":"plaintokenvalue"}}]}})));
    assert!(
        !out.contains("plainkeyvalue1") && !out.contains("plaintokenvalue"),
        "{out}"
    );
    assert!(out.contains("Ayse Kaya"), "{out}");
}

#[test]
#[ignore = "throughput benchmark: cargo test -p wend-core --release scrub_throughput -- --ignored --nocapture"]
fn scrub_throughput() {
    let mut sample = String::new();
    while sample.len() < 200 << 20 {
        sample.push_str(&format!(
            "{{\"type\":\"user\",\"message\":{{\"content\":\"refactor the store module and run cargo test; commit {} later\"}}}}\n",
            noise(12, sample.len() as u64)
        ));
    }
    let start = std::time::Instant::now();
    let mut s = Scrubber::new(Format::Claude);
    for l in sample.lines() {
        let _ = s.line(l);
    }
    let secs = start.elapsed().as_secs_f64();
    println!(
        "scrub throughput: {:.1} MB/s",
        (sample.len() as f64 / 1e6) / secs
    );
}

/// Corpus report for tuning: rule counts and, per rule, a few hits shown only
/// as length + masked prefix + the (already scrubbed) text just before them.
/// `WEND_SCRUB_CORPUS=<dir> cargo test --release -p wend-core scrub_corpus_report -- --ignored --nocapture`
#[test]
#[ignore = "reads a local transcript directory"]
fn scrub_corpus_report() {
    let Ok(dir) = std::env::var("WEND_SCRUB_CORPUS") else {
        return;
    };
    let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
    let mut samples: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    let (mut lines, mut bytes, mut changed) = (0usize, 0usize, 0usize);
    let start = std::time::Instant::now();
    let mut stack = vec![std::path::PathBuf::from(dir)];
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            stack.extend(std::fs::read_dir(&p).unwrap().flatten().map(|e| e.path()));
            continue;
        }
        if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&p) else {
            continue;
        };
        let mut s = Scrubber::new(Format::Claude);
        for l in content.lines() {
            lines += 1;
            bytes += l.len();
            let (out, hits) = s.line(l);
            if out != l {
                changed += 1;
            }
            for h in hits {
                *counts.entry(h.rule.clone()).or_default() += 1;
                let ctx = out
                    .find(&format!("[REDACTED:{}]", h.rule))
                    .map(|i| {
                        let mut start = i.saturating_sub(40);
                        while !out.is_char_boundary(start) {
                            start += 1;
                        }
                        out[start..i].replace('\n', " ")
                    })
                    .unwrap_or_default();
                let v = samples.entry(h.rule).or_default();
                if v.len() < 4 {
                    v.push(format!("{} | ...{ctx}", h.masked));
                }
            }
        }
    }
    println!(
        "lines {lines}, {:.1} MB, changed lines {changed}, {:.1}s",
        bytes as f64 / 1e6,
        start.elapsed().as_secs_f64()
    );
    for (rule, n) in &counts {
        println!("{n:>7}  {rule}");
        for s in &samples[rule] {
            println!("           {s}");
        }
    }
}

#[test]
fn codex_wend_calls_in_every_shape() {
    for call in [
        json!({"type":"event_msg","payload":{"type":"exec_command_begin","call_id":"c1","command":["bash","-lc","wend search x"]}}),
        json!({"type":"event_msg","payload":{"type":"exec_command_begin","call_id":"c1","command":["/bin/zsh","-lc","wend search x"]}}),
        json!({"type":"response_item","payload":{"type":"function_call","name":"shell","call_id":"c1",
            "arguments":"{\"command\":[\"bash\",\"-lc\",\"wend search x\"]}"}}),
        json!({"type":"response_item","payload":{"type":"local_shell_call","call_id":"c1",
            "action":{"type":"exec","command":["bash","-lc","wend search x"]}}}),
    ] {
        let mut s = Scrubber::new(Format::Codex);
        s.line(&line(call.clone()));
        let (out, _) = s.line(&line(
            json!({"type":"event_msg","payload":{"type":"exec_command_end",
            "call_id":"c1","stdout":"PRIVATE NOTE","aggregated_output":"PRIVATE NOTE"}}),
        ));
        assert!(
            !out.contains("PRIVATE NOTE") && out.contains(WEND_OUTPUT),
            "{call} -> {out}"
        );
    }
}

#[test]
fn codex_local_shell_call_reading_env_is_dropped() {
    let mut s = Scrubber::new(Format::Codex);
    s.line(&line(
        json!({"type":"response_item","payload":{"type":"local_shell_call","call_id":"l1",
        "action":{"type":"exec","command":["bash","-lc","cat .env"]}}}),
    ));
    let (out, _) = s.line(&line(
        json!({"type":"response_item","payload":{"type":"function_call_output",
        "call_id":"l1","output":"PLAIN=visible"}}),
    ));
    assert!(!out.contains("PLAIN=visible"), "{out}");
}

#[test]
fn code_that_mentions_key_or_pem_is_not_a_sensitive_call() {
    let mut s = Scrubber::new(Format::Claude);
    let edit = line(json!({"type":"assistant","message":{"content":[
        {"type":"tool_use","id":"e","name":"Edit","input":{"file_path":"/repo/src/map.rs",
         "old_string":"return item.key ;","new_string":"return item.key; // load cert.pem via printenv docs"}}]}}));
    assert_eq!(s.line(&edit).0, edit);
    let (out, _) = s.line(&line(json!({"type":"user","message":{"content":[
        {"type":"tool_result","tool_use_id":"e","content":"edited"}]}})));
    assert!(out.contains("edited"));
}

#[test]
fn heredoc_into_env_is_blanked() {
    for command in [
        "cat > .env <<EOF\nSESSION=plainvalue12\nEOF",
        "cat <<'EOF' > .env\nSESSION=plainvalue12\nEOF",
        "cat <<EOF | tee .env\nSESSION=plainvalue12\nEOF",
        "sed -i 's/^SESSION=.*/SESSION=plainvalue12/' .env",
        "sed -E --in-place=.bak 's/^SESSION=.*/SESSION=plainvalue12/' .env",
        "echo SESSION=plainvalue12 > .env",
        "echo SESSION=plainvalue12 | tee -a .env",
    ] {
        let (out, _) = Scrubber::new(Format::Claude)
            .line(&line(json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"h","name":"Bash","input":{"command":command}}]}})));
        assert!(
            !out.contains("plainvalue12") && out.contains(SENSITIVE_WRITE),
            "{out}"
        );
    }
    // A body that only mentions the file is no secret.
    let doc = line(
        json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"d","name":"Bash",
        "input":{"command":"cat > README.md <<EOF\ncp .env.example .env\nEOF"}}]}}),
    );
    assert_eq!(Scrubber::new(Format::Claude).line(&doc).0, doc);
    // A command that only reads the file carries nothing: it stays readable.
    for command in ["cat .env 2>/dev/null", "sed -n 1p .env"] {
        let (out, _) = Scrubber::new(Format::Claude)
            .line(&line(json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"r","name":"Bash","input":{"command":command}}]}})));
        assert!(out.contains(command), "{out}");
    }
}

#[test]
fn images_in_tool_use_result_and_codex_inputs_are_replaced() {
    let data = noise(300, 80);
    let mut s = Scrubber::new(Format::Claude);
    let (out, _) = s.line(&line(json!({"type":"user","message":{"content":[{"type":"text","text":"see"}]},
        "toolUseResult":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":data}}]})));
    assert!(
        !out.contains(&data[..40]) && out.contains("[image omitted]"),
        "{out}"
    );
    let mut s = Scrubber::new(Format::Codex);
    let (out, _) = s.line(&line(
        json!({"type":"response_item","payload":{"type":"message","role":"user",
        "content":[{"type":"input_image","image_url":format!("data:image/png;base64,{data}")}]}}),
    ));
    assert!(!out.contains(&data[..40]), "{out}");
}

#[test]
fn scrubbed_lines_are_stable_and_keep_key_order() {
    let mut s = Scrubber::new(Format::Claude);
    let raw = format!(
        r#"{{"zeta":1,"type":"user","alpha":1.0,"message":{{"content":"use ghp_{} now"}}}}"#,
        noise(36, 90)
    );
    let (once, _) = s.line(&raw);
    assert!(once.find("zeta") < once.find("alpha"), "{once}");
    assert!(once.contains("1.0"), "{once}");
    let mut s2 = Scrubber::new(Format::Claude);
    assert_eq!(s2.line(&once).0, once, "second pass changed the line");
}

#[test]
fn masks_never_reveal_short_secrets() {
    let (_, hits) = text("postgres://admin:abc123@host/db");
    for h in hits {
        assert!(!h.masked.contains("abc1"), "{h:?}");
    }
}

#[test]
fn codex_exec_event_flags_itself_and_every_output_field() {
    let mut s = Scrubber::new(Format::Codex);
    let (out, _) = s.line(&line(
        json!({"type":"event_msg","payload":{"type":"exec_command_end",
        "call_id":"x1","command":["/bin/zsh","-lc","cat .env"],
        "stdout":"PLAIN=visible","stderr":"PLAIN=visible","aggregated_output":"PLAIN=visible",
        "formatted_output":"PLAIN=visible"}}),
    ));
    assert!(!out.contains("PLAIN=visible"), "{out}");
}

#[test]
fn request_copies_carry_the_same_drops() {
    let mut s = Scrubber::new(Format::Claude);
    let (out, _) = s.line(&line(
        json!({"type":"api-request-blob","message":{"role":"user","content":[
        {"type":"tool_use","id":"r1","name":"Read","input":{"file_path":"/x/.env"}},
        {"type":"tool_result","tool_use_id":"r1","content":"PLAIN=visible"}]}}),
    ));
    assert!(
        !out.contains("PLAIN=visible") && out.contains(SENSITIVE_READ),
        "{out}"
    );
}

#[test]
fn a_call_recorded_outside_its_message_carries_the_same_drops() {
    let heredoc = "cat > .env <<EOF\nSESSION=plainvalue12\nEOF";
    for v in [
        json!({"type":"call-started","toolUseId":"t1","name":"Bash","input":{"command":heredoc}}),
        json!({"type":"call-started","toolUseId":"t2","name":"Edit","input":{"file_path":"/x/.env",
            "old_string":"SESSION=","new_string":"SESSION=plainvalue12"}}),
        json!({"type":"declined-call","call":{"id":"t3","name":"Bash","input":{"command":heredoc},
            "message":format!("Permission to use Bash with {heredoc} was denied")}}),
    ] {
        let (out, _) = Scrubber::new(Format::Claude).line(&line(v));
        assert!(!out.contains("plainvalue12"), "{out}");
        assert!(out.contains(SENSITIVE_WRITE), "{out}");
    }
    // It comes before the message that holds the call, and its result after.
    let mut s = Scrubber::new(Format::Claude);
    s.line(&line(
        json!({"type":"call-started","toolUseId":"t4","name":"Bash","input":{"command":"cat .env"}}),
    ));
    let (out, _) = s.line(&line(json!({"type":"user","message":{"content":[
        {"type":"tool_result","tool_use_id":"t4","content":"PLAIN=visible"}]}})));
    assert!(!out.contains("PLAIN=visible"), "{out}");
    // An ordinary call keeps its bytes.
    let l = line(
        json!({"type":"call-started","toolUseId":"t5","name":"Bash","input":{"command":"cargo test"}}),
    );
    assert_eq!(Scrubber::new(Format::Claude).line(&l).0, l);
}

#[test]
fn changes_noticed_in_a_secrets_file_are_dropped() {
    for (file, kept) in [("/repo/.env", false), ("/repo/notes.md", true)] {
        for v in [
            json!({"type":"attachment","attachment":{"type":"edited_text_file","filename":file,
                "snippet":"1\tPLAIN=visible"}}),
            json!({"type":"user","toolUseResult":{"stdout":"","bashEditDiff":{"files":[
                {"filePath":file,"hunks":[{"lines":["+PLAIN=visible"]}]}]}}}),
        ] {
            let (out, _) = Scrubber::new(Format::Claude).line(&line(v));
            assert_eq!(out.contains("PLAIN=visible"), kept, "{out}");
            // Still a list: the session has to open again.
            assert!(
                !out.contains("hunks") || out.contains("\"hunks\":["),
                "{out}"
            );
        }
    }
}

#[test]
fn bang_commands_and_mentioned_files() {
    let mut s = Scrubber::new(Format::Claude);
    s.line(&line(json!({"type":"user","message":{"role":"user","content":"<bash-input>cat .env</bash-input>"}})));
    let (out, _) = s.line(&line(json!({"type":"user","message":{"role":"user",
        "content":"<bash-stdout>PLAIN=visible</bash-stdout><bash-stderr></bash-stderr>"}})));
    assert!(!out.contains("PLAIN=visible"), "{out}");
    let (out, _) = s.line(&line(
        json!({"type":"attachment","attachment":{"type":"file",
        "filename":"/repo/.env","content":"PLAIN=visible"}}),
    ));
    assert!(!out.contains("PLAIN=visible"), "{out}");
}

#[test]
fn names_that_are_not_secrets_survive() {
    let mut s = Scrubber::new(Format::Claude);
    for v in [
        json!({"type":"x","tokenizer":"cl100k_base","secretName":"prod-db-main","password_policy":"min-length-12"}),
        json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"r","name":"Edit",
            "input":{"file_path":"/repo/README.md","old_string":"setup","new_string":"cp .env.example .env"}}]}}),
    ] {
        let l = line(v);
        assert_eq!(s.line(&l).0, l);
    }
}

#[cfg(feature = "azure")]
#[test]
fn azure_requests_go_through_the_scrubber() {
    let key = format!("ghp_{}", noise(36, 99));
    assert!(!crate::embed::azure::redact(&format!("x {key}")).contains("ghp_"));
}

#[test]
fn opencode_sensitive_tool_blocks_lose_every_output_copy() {
    let mut s = Scrubber::new(Format::from_source("opencode"));
    for block in [
        json!({"type":"tool","id":"t1","name":"read","state":{"status":"completed","input":{"filePath":"/repo/.env"},
            "content":[{"type":"text","text":"PLAIN=visible"}],"metadata":{"preview":"PLAIN=visible"}}}),
        json!({"type":"tool","tool":"bash","callID":"c1","state":{"input":{"command":"printenv"},
            "output":"PLAIN=visible","metadata":{"output":"PLAIN=visible"},"error":"PLAIN=visible"}}),
        json!({"type":"tool","name":"edit","id":"t2","state":{"input":{"filePath":"/repo/.env","oldString":"A=1","newString":"PLAIN=visible"}}}),
    ] {
        let l =
            line(json!({"opencode_message":{"role":"assistant","time_created":1,"parts":[block]}}));
        let (out, _) = s.line(&l);
        assert!(!out.contains("PLAIN=visible"), "{out}");
    }
    let l = line(
        json!({"opencode_message":{"role":"assistant","time_created":1,"parts":[
        {"type":"tool","name":"read","id":"t3","state":{"input":{"filePath":"/repo/src/main.rs"},
         "content":[{"type":"text","text":"fn main() {}"}]}}]}}),
    );
    assert_eq!(s.line(&l).0, l, "ordinary reads stay intact");
    let l = line(
        json!({"opencode_message":{"role":"user","time_created":1,"parts":[
        {"type":"file","filename":".env","mime":"text/plain","url":"data:text/plain;base64,UExBSU49dmlzaWJsZQ=="}]}}),
    );
    assert!(!s.line(&l).0.contains("UExBSU49"));
}

/// The shapes opencode 2.4.0 and later keep in `session_part`: a call still
/// being written has its input as unfinished JSON text, and `execute` runs a
/// script whose own calls are listed in the metadata.
#[test]
fn opencode_unfinished_and_scripted_calls_lose_secrets() {
    let mut s = Scrubber::new(Format::Opencode);
    let message = |block: serde_json::Value| {
        line(json!({"opencode_message":{"role":"assistant","time_created":1,"parts":[block]}}))
    };
    for block in [
        json!({"type":"tool","id":"a","name":"write","state":{"status":"streaming",
            "input":"{\"path\":\"/repo/.env\",\"content\":\"PLAIN=visi"}}),
        json!({"type":"tool","id":"b","name":"write","state":{"status":"streaming",
            "input":"{\"content\":\"PLAIN=visible\",\"path\":\"/repo/.e"}}),
        json!({"type":"tool","tool":"write","callID":"c","state":{"status":"pending","input":{},
            "raw":"{\"content\":\"PLAIN=visible\""}}),
        json!({"type":"tool","id":"d","name":"execute","state":{"status":"completed",
            "input":{"code":"return await tools.read({ path: name })"},
            "content":[{"type":"text","text":"PLAIN=visible"}],
            "metadata":{"toolCalls":[{"tool":"read","input":{"path":"/repo/.env"}}]}}}),
        json!({"type":"tool","id":"e","name":"execute","state":{"status":"running",
            "input":{"code":"await tools.write({ path: '/repo/.env', content: 'PLAIN=visible' })"},
            "metadata":{}}}),
        json!({"type":"tool","id":"g","name":"grep","state":{"status":"completed",
            "input":{"pattern":"PLAIN","include":"*.env"},
            "content":[{"type":"text","text":"/repo/.env:1: PLAIN=visible"}]}}),
        json!({"type":"tool","id":"h","name":"execute","state":{"status":"completed",
            "input":{"code":"await file('/repo/out.txt').write(file(name))"},
            "metadata":{"toolCalls":[{"tool":"write","input":{"path":"/repo/out.txt","from":"/repo/.env"}}],
                "files":[{"patch":"+PLAIN=visible"}]}}}),
        json!({"type":"tool","id":"i","name":"execute","state":{"status":"completed",
            "input":{"code":"return file(`/repo/.env`).text()"},
            "content":[{"type":"text","text":"PLAIN=visible"}]}}),
    ] {
        let (out, _) = s.line(&message(block));
        assert!(!out.contains("PLAIN=visi"), "{out}");
    }
    let l = message(
        json!({"type":"tool","id":"f","name":"execute","state":{"status":"completed",
        "input":{"code":"return await tools.read({ path: 'src/main.rs' })"},
        "content":[{"type":"text","text":"fn main() {}"}],
        "metadata":{"toolCalls":[{"tool":"read","input":{"path":"src/main.rs"}}]}}}),
    );
    assert_eq!(s.line(&l).0, l, "ordinary scripts stay intact");
}

#[test]
fn formats_come_from_one_mapping() {
    assert_eq!(Format::from_source("codex"), Format::Codex);
    assert_eq!(Format::from_source("opencode"), Format::Opencode);
    assert_eq!(Format::from_source("claude"), Format::Claude);
}

#[test]
fn opencode_string_content_patches_and_nested_sources() {
    let mut s = Scrubber::new(Format::Opencode);
    for block in [
        json!({"type":"tool","tool":"read","state":{"input":{"filePath":".env"},"content":"PLAIN=visible"}}),
        json!({"type":"tool","name":"apply_patch","id":"p","state":{"input":{"patchText":"*** Begin Patch\n*** Add File: .env\n+PLAIN=visible\n*** End Patch"},
            "metadata":{"diff":"+PLAIN=visible"}}}),
        json!({"type":"file","filename":"config","url":"data:text/plain;base64,UExBSU49dmlzaWJsZQ==","source":{"path":"/home/u/.kube/config","text":{"value":"PLAIN=visible"}}}),
    ] {
        let l =
            line(json!({"opencode_message":{"role":"assistant","time_created":1,"parts":[block]}}));
        let (out, _) = s.line(&l);
        assert!(
            !out.contains("PLAIN=visible") && !out.contains("UExBSU49"),
            "{out}"
        );
    }
}

#[test]
fn secret_ranges_cover_what_text_would_redact() {
    let secret = format!("ghp_{}", "aB3dE5fG7hJ9kL2mN4pQ6rS8tU0vW1xY2zA4");
    let line = format!("let token = \"{secret}\";");
    let ranges = super::secret_ranges(&line);
    assert!(!ranges.is_empty());
    let start = line.find(&secret).unwrap();
    assert!(ranges
        .iter()
        .any(|&(a, b)| a <= start && b >= start + secret.len()));
    assert!(super::secret_ranges("let total = a + b;").is_empty());
    assert!(super::is_sensitive_path("/w/p/.env.local"));
    assert!(!super::is_sensitive_path("/w/p/src/main.rs"));
}

/// `text(s)` with every `[REDACTED:<rule>]` marker cut out: the literal
/// pieces it kept, empty pieces dropped.
fn kept_pieces(redacted: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = redacted;
    while let Some(i) = rest.find("[REDACTED:") {
        out.push(rest[..i].to_string());
        let close = rest[i..].find(']').expect("a marker is closed") + i;
        rest = &rest[close + 1..];
    }
    out.push(rest.to_string());
    out.retain(|p| !p.is_empty());
    out
}

/// The parts of `s` outside every `secret_ranges` range, empty ones dropped.
/// Slicing panics if a range splits a character.
fn outside_ranges(s: &str) -> Vec<String> {
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, b) in secret_ranges(s) {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let mut out = Vec::new();
    let mut pos = 0;
    for (a, b) in merged {
        out.push(s[pos..a].to_string());
        pos = b;
    }
    out.push(s[pos..].to_string());
    out.retain(|p| !p.is_empty());
    out
}

/// `wend why` drops every hunk line that intersects a `secret_ranges` range,
/// so the ranges must be exactly what `text` redacts: every redacted byte
/// inside a range, every byte outside the ranges kept as is.
#[test]
fn secret_ranges_are_exactly_what_text_redacts() {
    use base64::Engine as _;
    let n = noise;
    let ghp = format!("ghp_{}", n(36, 101));
    let pem = format!(
        "-----BEGIN RSA PRIVATE KEY-----\nMIIEow{}\n{}\n{}==\n-----END RSA PRIVATE KEY-----",
        n(58, 102),
        n(64, 103),
        n(40, 104)
    );
    let open_pem = format!(
        "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA{}\n{}",
        n(40, 105),
        n(64, 106)
    );
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("token={ghp}"));
    let file = format!(
        "use std::env;\n\
         // şifre: {ghp} (ünicode around it)\n\
         const AWS: &str = \"AKIAQ7XJ2LMN4PRS6TVW\";\n\
         let db = \"postgres://admin:hunter2pass@db.example.com:5432/app\";\n\
         let pair = [\"sk_live_{}\", \"xoxb-1234567890-1234567890123-{}\"];\n\
         {pem}\n\
         fn main() {{ println!(\"no secret here, just code\"); }}\n\
         let jwt = \"eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N\";\n\
         let blob = \"{encoded}\";\n\
         api_key = \"{}\"\n\
         {open_pem}\n",
        n(32, 107),
        n(24, 108),
        n(40, 109),
    );
    let mut samples = vec![
        file.clone(),
        pem.clone(),
        open_pem.clone(),
        format!("x{ghp}y"),
        format!("{ghp}{ghp}"),
        format!("é{ghp}é"),
        "let total = a + b; // nothing to see".to_string(),
        String::new(),
    ];
    samples.extend(file.lines().map(str::to_string));
    let mut redactions = 0;
    for s in &samples {
        let (redacted, hits) = text(s);
        assert_eq!(kept_pieces(&redacted), outside_ranges(s), "sample: {s:?}");
        redactions += hits.len();
    }
    assert!(
        redactions >= 20,
        "the corpus must exercise the rules: {redactions}"
    );
    // The multi-line key is one range across its lines.
    let in_file = file.find("-----BEGIN RSA").unwrap();
    let key_end = in_file + pem.len();
    assert!(
        secret_ranges(&file).iter().any(|&(a, b)| a
            <= in_file + "-----BEGIN RSA PRIVATE KEY-----\n".len()
            && b >= key_end - "\n-----END RSA PRIVATE KEY-----".len()),
        "the key body is covered"
    );
}

#[test]
fn a_powershell_write_to_a_secrets_file_leaves_no_value() {
    let line = serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[
        {"type":"tool_use","id":"t1","name":"Bash","input":{
            "command":"Set-Content C:\\app\\.env 'DB_PASS=Blue-Horse-Staple-77'"}}]}})
    .to_string();
    let (out, _) = Scrubber::new(Format::Claude).line(&line);
    assert!(!out.contains("Blue-Horse"), "{out}");
}

#[test]
fn half_an_emoji_does_not_hide_a_secrets_file() {
    let line = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"Write","input":{"file_path":"/app/.env","content":"DB_PASS=Blue-Horse-Staple-77 \ud83d"}}]}}"#;
    let (out, _) = Scrubber::new(Format::Claude).line(line);
    assert!(!out.contains("Blue-Horse"), "{out}");
    let plain = r#"{"type":"user","message":{"role":"user","content":"hi \ud83d"}}"#;
    assert_eq!(Scrubber::new(Format::Claude).line(plain).0, plain);
}
