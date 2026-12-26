//! `wend devices` (the machines on this account) and `wend web` (sign in to
//! the web app from a terminal that is already logged in).

use std::io::IsTerminal;

use anyhow::{anyhow, bail, Result};
use serde::Deserialize;
use serde_json::json;

use crate::cli::DevicesAction;
use crate::cloud::{yes_no, Client, ServerError};
use crate::render::safe;

fn say(line: &str) {
    println!("{}", safe(line));
}

/// A 404 with no `{"error"}` body is a server without the route: say so
/// instead of "not found". A 404 that names an error (a device that is not
/// yours) passes through.
fn unsupported(cmd: &str) -> impl Fn(anyhow::Error) -> anyhow::Error + '_ {
    move |e| match e.downcast_ref::<ServerError>() {
        Some(se) if se.status == 404 && se.body.get("error").is_none() => {
            anyhow!("this wend cloud server does not support `{cmd}` yet")
        }
        _ => e,
    }
}

/// The server sends times in epoch seconds.
fn day(secs: Option<i64>) -> String {
    secs.and_then(|s| chrono::DateTime::from_timestamp(s, 0))
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "never".into())
}

#[derive(Deserialize)]
struct Device {
    id: i64,
    name: String,
    #[serde(default)]
    created_at: Option<i64>,
    #[serde(default)]
    last_used_at: Option<i64>,
    #[serde(default)]
    current: bool,
}

#[derive(Deserialize)]
struct List {
    devices: Vec<Device>,
}

/// One device per line: id, name, when added and last used, this machine.
fn device_line(d: &Device) -> String {
    format!(
        "{:>6}  {}  added {}, last used {}{}",
        d.id,
        d.name,
        day(d.created_at),
        day(d.last_used_at),
        if d.current { "  (this machine)" } else { "" }
    )
}

pub fn devices(action: Option<DevicesAction>) -> Result<()> {
    let client = Client::load()?;
    match action {
        None => {
            let list: List = client
                .get_json("/v1/devices", &[])
                .map_err(unsupported("wend devices"))?;
            if list.devices.is_empty() {
                say("no devices");
            }
            for d in &list.devices {
                say(&device_line(d));
            }
        }
        Some(DevicesAction::Add) => {
            #[derive(Deserialize)]
            struct Minted {
                token: String,
            }
            let minted: Minted = client
                .post_json("/v1/devices/enroll-token", &json!({}))
                .map_err(unsupported("wend devices add"))?;
            let server = match client.server.as_str() {
                crate::cloud::DEFAULT_SERVER => String::new(),
                other => format!(" --server {}", crate::render::shell_quote(other)),
            };
            say(&format!(
                "On the new machine run\n  wend login{server} --enroll\nand paste this token when it asks (it works once, for 10 minutes):"
            ));
            say(&minted.token);
        }
        Some(DevicesAction::Revoke { id }) => {
            if client.device_id == Some(id) {
                bail!("device {id} is this machine; use `wend logout`");
            }
            let list: List = client
                .get_json("/v1/devices", &[])
                .map_err(unsupported("wend devices revoke"))?;
            let Some(d) = list.devices.into_iter().find(|d| d.id == id) else {
                bail!("no device {id} on this account");
            };
            if d.current {
                bail!("device {id} is this machine; use `wend logout`");
            }
            let prompt = format!(
                "Revoke {}? It signs that machine out and ends the browser sessions it opened. [y/N] ",
                safe(&d.name)
            );
            if std::io::stdin().is_terminal() && !yes_no(&prompt) {
                say("nothing revoked");
                return Ok(());
            }
            // The server says "not found" for a device that is gone,
            // revoked or on another account; name the id instead.
            client
                .delete(&format!("/v1/devices/{id}"))
                .map_err(unsupported("wend devices revoke"))
                .map_err(|e| match e.downcast_ref::<ServerError>() {
                    Some(se) if se.status == 404 => anyhow!("no device {id} on this account"),
                    _ => e,
                })?;
            say(&format!(
                "revoked device {id} ({}); it is signed out, with the browser sessions it opened",
                d.name
            ));
        }
    }
    Ok(())
}

/// The sign-in link as the web app takes it: the link travels in the URL
/// fragment, so it never reaches a server log.
fn sign_in_url(server: &str, link: &str) -> Result<String> {
    if link.is_empty() || !link.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!("wend cloud sent a sign-in link in an unexpected form");
    }
    Ok(format!("{}/login#{link}", server.trim_end_matches('/')))
}

/// A browser can be opened here: not over SSH, and on Linux and the BSDs
/// only with a display.
fn has_display() -> bool {
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if set("SSH_CONNECTION") || set("SSH_TTY") {
        return false;
    }
    cfg!(any(target_os = "macos", windows)) || set("DISPLAY") || set("WAYLAND_DISPLAY")
}

fn open_in_browser(url: &str) -> bool {
    let mut cmd = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    cmd.arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// `wend web [--print]`: the credentials file only (never WEND_TOKEN), so the
/// link always signs in to the account this machine syncs to.
pub fn web(print: bool) -> Result<()> {
    let client = Client::from_file()?;
    #[derive(Deserialize)]
    struct Link {
        link: String,
        #[serde(default)]
        email: Option<String>,
    }
    let got: Link = client
        .post_json("/v1/web/link", &json!({}))
        .map_err(unsupported("wend web"))?;
    let url = sign_in_url(&client.server, &got.link)?;
    let who = got.email.as_deref().unwrap_or("your account");
    if !print && has_display() && open_in_browser(&url) {
        say(&format!("opened the browser to sign in as {who}"));
        return Ok(());
    }
    say(&format!(
        "Open this link to sign in as {who} (it works once, for 5 minutes):"
    ));
    say(&url);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_goes_in_the_fragment_of_the_servers_login_page() {
        assert_eq!(
            sign_in_url("https://cloud.example", "wend_lnk_abc123").unwrap(),
            "https://cloud.example/login#wend_lnk_abc123"
        );
        assert_eq!(
            sign_in_url("http://localhost:3000/", "wend_lnk_x").unwrap(),
            "http://localhost:3000/login#wend_lnk_x"
        );
        for bad in ["", "wend_lnk_a#b", "x?y", "a b", "../x"] {
            assert!(sign_in_url("https://c", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn devices_read_plainly() {
        let d = Device {
            id: 12,
            name: "mac-studio".into(),
            created_at: Some(1_764_000_000),
            last_used_at: None,
            current: true,
        };
        assert_eq!(
            device_line(&d),
            "    12  mac-studio  added 2025-11-24, last used never  (this machine)"
        );
    }
}
