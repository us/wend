//! `wend update`: replace this binary with the newest GitHub Release.
//!
//! Standalone by design: it needs no index, no store, and no new dependency.
//! HTTP and unpacking go through `curl` and `tar`, which also keeps the
//! feature working on every release target (macOS arm64/x64, Linux
//! gnu/musl, Windows x64) without platform crates.
//!
//! Asset contract (see `.github/workflows/release.yml`): unix targets ship
//! `wend-<target>.tar.gz` holding a `wend` binary, Windows ships
//! `wend-<target>.zip` holding `wend.exe`, each with a `.sha256` sidecar.

use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The repository whose Releases carry the binaries.
const RELEASES_LATEST: &str = "https://api.github.com/repos/us/wend/releases/latest";

/// Release target triple plus the archive extension that target ships.
fn release_target() -> Result<(&'static str, &'static str), String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok(("aarch64-apple-darwin", "tar.gz")),
        ("macos", "x86_64") => Ok(("x86_64-apple-darwin", "tar.gz")),
        // The static build stays the static build: the other one does not
        // start on Alpine or an old glibc.
        ("linux", "x86_64") if cfg!(target_env = "musl") => {
            Ok(("x86_64-unknown-linux-musl", "tar.gz"))
        }
        ("linux", "x86_64") => Ok(("x86_64-unknown-linux-gnu", "tar.gz")),
        ("linux", "aarch64") => Ok(("aarch64-unknown-linux-musl", "tar.gz")),
        ("windows", "x86_64") => Ok(("x86_64-pc-windows-msvc", "zip")),
        (os, arch) => Err(format!(
            "no prebuilt binary for {os}-{arch}; install from source instead: \
             cargo install --path crates/wend-cli"
        )),
    }
}

/// True when `latest` is strictly newer than `current`. Both are dot-separated
/// numbers (`1.2.10` beats `1.2.9`); a non-version never counts as newer.
fn is_newer_version(latest: &str, current: &str) -> bool {
    let parse = |v: &str| {
        v.split('.')
            .map(|p| p.parse::<u64>().ok())
            .collect::<Option<Vec<_>>>()
    };
    match (parse(latest), parse(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

/// `wend update` installs the newest release over this binary;
/// `wend update --check` only reports what the newest release is.
pub fn run(args: &[String]) -> anyhow::Result<()> {
    let check_only = args.iter().any(|a| a == "--check");
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!(
            "usage:\n\
             \x20 wend update           install the newest release over this binary\n\
             \x20 wend update --check   only report what the newest release is\n"
        );
        return Ok(());
    }
    let current = env!("CARGO_PKG_VERSION");
    let (target, ext) = release_target().map_err(|e| anyhow::anyhow!("{e}"))?;
    let asset = format!("wend-{target}.{ext}");
    let latest = fetch_latest(&asset).map_err(|detail| anyhow::anyhow!("wend update: {detail}"))?;
    if !is_newer_version(&latest.version, current) {
        println!("wend {current} is the newest release");
        return Ok(());
    }
    if check_only {
        println!(
            "update available: {current} -> {}: run `wend update` to install it",
            latest.version
        );
        return Ok(());
    }
    install(&latest, current)
}

/// What the newest release is: its version and where its asset lives.
#[derive(Clone)]
struct Release {
    version: String,
    asset_url: String,
    checksum_url: String,
}

/// Read the newest release off the GitHub API with curl, which keeps this
/// updater free of HTTP dependencies. curl honours the proxy environment, so
/// a blackholed network fails here rather than hanging.
fn fetch_latest(asset: &str) -> Result<Release, String> {
    let body = curl_api(RELEASES_LATEST)?;
    let json: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|e| format!("the releases API answered what is not JSON: {e}"))?;
    fetch_latest_parsing(&json, asset)
}

/// The version and the asset URL out of one releases API answer, so the
/// parsing is testable without the network.
fn fetch_latest_parsing(json: &serde_json::Value, asset: &str) -> Result<Release, String> {
    let tag = json
        .get("tag_name")
        .and_then(|t| t.as_str())
        .ok_or_else(|| "the releases API answered without a tag_name".to_string())?;
    let version = tag.trim_start_matches('v').to_string();
    if !is_newer_version(&version, "0") && version != "0" && version.parse::<u64>().is_err() {
        // Reject non-versions ("nightly", ...); accept anything shaped like one.
        let shaped = !version.is_empty()
            && version
                .split('.')
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
        if !shaped {
            return Err(format!(
                "the newest release is tagged {tag:?}, which is no version"
            ));
        }
    }
    let assets = json
        .get("assets")
        .and_then(|a| a.as_array())
        .cloned()
        .unwrap_or_default();
    let url_of = |name: &str| {
        assets.iter().find_map(|a| {
            if a.get("name").and_then(|n| n.as_str()) == Some(name) {
                a.get("browser_download_url")
                    .and_then(|u| u.as_str())
                    .map(str::to_string)
            } else {
                None
            }
        })
    };
    let Some(asset_url) = url_of(asset) else {
        return Err(format!("the newest release carries no {asset}"));
    };
    let Some(checksum_url) = url_of(&format!("{asset}.sha256")) else {
        return Err(format!(
            "the newest release carries no checksum for {asset}; if it is minutes old, try again shortly"
        ));
    };
    Ok(Release {
        version,
        asset_url,
        checksum_url,
    })
}

/// GET a URL to memory. Anything curl reports becomes text the person can act on.
///
/// An API token rides along when one is in the environment: anonymous calls share
/// 60 requests an hour per IP, while a token gets 5000. Nothing is stored
/// anywhere; the token only travels in this request.
fn curl_api(url: &str) -> Result<Vec<u8>, String> {
    let mut command = Command::new("curl");
    command.args([
        "-fsSL",
        "--max-time",
        "25",
        "-H",
        "Accept: application/vnd.github+json",
        url,
    ]);
    // On stdin, because every user of the machine can read a command line.
    let header = github_token().map(|token| format!("Authorization: Bearer {token}\n"));
    if header.is_some() {
        command.args(["-H", "@-"]);
    }
    let out = output_with_stdin(&mut command, header.unwrap_or_default().as_bytes())
        .map_err(|e| format!("curl is not installed or cannot run: {e}"))?;
    if !out.status.success() {
        let detail = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(api_error(&if detail.is_empty() {
            format!("curl exited with {}", out.status)
        } else {
            detail
        }));
    }
    Ok(out.stdout)
}

/// What to do about an API call that failed, from what curl said.
fn api_error(detail: &str) -> String {
    if ["error: 403", "error: 429"]
        .iter()
        .any(|e| detail.contains(e))
    {
        return format!(
            "GitHub refused to answer ({detail}). Most likely this address used up the 60 requests \
             an hour that GitHub allows without a token. Try again in an hour, set GITHUB_TOKEN, \
             or install the newest release without the API: {}",
            installer()
        );
    }
    format!("cannot reach GitHub Releases: {detail}")
}

/// The command that installs the newest release. It does not use the API.
fn installer() -> &'static str {
    if cfg!(windows) {
        "irm https://wend.usxperiments.com/install.ps1 | iex"
    } else {
        "curl -fsSL https://wend.usxperiments.com/install.sh | sh"
    }
}

/// Run a command that reads `input` on its stdin and collect its output.
fn output_with_stdin(cmd: &mut Command, input: &[u8]) -> std::io::Result<std::process::Output> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        // A child that ended early has its own error to report.
        let _ = stdin.write_all(input);
    }
    child.wait_with_output()
}

/// A GitHub API token from the environment, when the person has one.
fn github_token() -> Option<String> {
    ["GH_TOKEN", "GITHUB_TOKEN"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .map(|token| token.trim().to_string())
        .find(|token| !token.is_empty())
}

/// Download a URL to a file.
fn download(url: &str, dest: &Path) -> Result<(), String> {
    // `file://` URLs only appear in tests; real assets are https.
    if let Some(path) = url.strip_prefix("file://") {
        std::fs::copy(path, dest).map_err(|e| format!("cannot copy test fixture: {e}"))?;
        return Ok(());
    }
    let status = Command::new("curl")
        .args(["-fsSL", "--max-time", "120", "-o"])
        .arg(dest)
        .arg(url)
        .status()
        .map_err(|e| format!("curl is not installed or cannot run: {e}"))?;
    if !status.success() {
        return Err(format!("curl exited with {status} downloading the release"));
    }
    Ok(())
}

/// Fetch the archive, check it, and swap it over this binary.
fn install(latest: &Release, current: &str) -> anyhow::Result<()> {
    let exe = std::env::current_exe()
        .map_err(|e| anyhow::anyhow!("wend update: cannot find this binary: {e}"))?;
    install_to(latest, current, &exe)
}

/// The same swap onto an explicit path, so tests drive the whole chain without
/// touching the test binary they are running inside of.
fn install_to(latest: &Release, current: &str, exe: &Path) -> anyhow::Result<()> {
    // Counted, because one process can install twice: two tests in one binary share
    // a pid, and a shared work directory would have them unpacking over each other.
    static INSTALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = INSTALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let work: PathBuf =
        std::env::temp_dir().join(format!("wend-update-{}-{n}", std::process::id()));
    private_dir(&work)
        .map_err(|e| anyhow::anyhow!("wend update: cannot create {}: {e}", work.display()))?;
    let cleanup = || std::fs::remove_dir_all(&work).ok();
    let failed = |message: String| -> anyhow::Error {
        cleanup();
        anyhow::anyhow!("{message}")
    };

    let archive_name = latest
        .asset_url
        .rsplit('/')
        .next()
        .unwrap_or("wend-release");
    let archive = work.join(archive_name);
    if let Err(detail) = download(&latest.asset_url, &archive) {
        return Err(failed(format!(
            "wend update: the download failed: {detail}"
        )));
    }
    let checksum_file = work.join(format!("{archive_name}.sha256"));
    if let Err(detail) = download(&latest.checksum_url, &checksum_file) {
        return Err(failed(format!(
            "wend update: refusing: no checksum to check the download against: {detail}"
        )));
    }
    if let Err(detail) = check_sha256(&archive, &checksum_file) {
        return Err(failed(format!(
            "wend update: refusing: the checksum does not match: {detail}"
        )));
    }
    // `tar` unpacks both formats: bsdtar reads .tar.gz and .zip alike, and it
    // ships with Windows 10+, so this stays dependency-free on every target.
    let tar = Command::new("tar")
        .arg("-xf")
        .arg(&archive)
        .current_dir(&work)
        .status()
        .map_err(|e| failed(format!("wend update: cannot unpack the release: {e}")))?;
    if !tar.success() {
        return Err(failed(format!(
            "wend update: cannot unpack the release: tar exited {tar}"
        )));
    }
    let bin_name = exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "wend".to_string());
    let fresh = work.join(&bin_name);
    if !fresh.is_file() {
        // Fallback to the plain unix name when the exe path has none.
        let alt = work.join("wend");
        if !alt.is_file() {
            return Err(failed(format!(
                "wend update: the release holds no {bin_name} binary"
            )));
        }
        std::fs::rename(&alt, &fresh).map_err(|e| failed(format!("wend update: {e}")))?;
    }
    let reported = output_of(Command::new(&fresh).arg("--version")).map_err(|e| {
        failed(format!(
            "wend update: the downloaded binary does not run: {e}"
        ))
    })?;
    let reported = String::from_utf8_lossy(&reported.stdout).trim().to_string();
    if reported != format!("wend {}", latest.version) {
        return Err(failed(format!(
            "wend update: refusing: the download reports {reported:?}, want {:?}",
            format!("wend {}", latest.version)
        )));
    }
    swap_over(&fresh, exe).map_err(|e| failed(format!("wend update: {e}")))?;
    cleanup();
    let mut out = std::io::stdout();
    writeln!(
        out,
        "updated wend {current} -> {} at {}",
        latest.version,
        exe.display()
    )?;
    writeln!(out, "`wend setup` brings your agents up to date too")?;
    Ok(())
}

/// A new folder that only this user can open. One that is already there is an
/// error: the temp folder is shared, so it could be somebody else's.
fn private_dir(path: &Path) -> std::io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Run a binary written moments ago and collect its output. On Linux a
/// child forked elsewhere in this process (a parallel thread spawning
/// anything) can still hold the write descriptor of that file until it
/// execs, and the exec fails with ETXTBSY: retried a few times, briefly.
fn output_of(cmd: &mut Command) -> std::io::Result<std::process::Output> {
    let mut tries = 0;
    loop {
        match cmd.output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 10 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            other => return other,
        }
    }
}

/// The folder of the running wend is not ours to write, for example after an
/// install with sudo. The installer picks one that is.
fn cannot_write(exe: &Path, e: &std::io::Error) -> String {
    format!(
        "cannot write next to {}: {e}\nInstall the new version into a folder of yours: {}",
        exe.display(),
        installer()
    )
}

#[cfg(unix)]
fn swap_over(fresh: &Path, exe: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let staged = exe.with_extension("new");
    std::fs::copy(fresh, &staged).map_err(|e| cannot_write(exe, &e))?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("cannot chmod the new binary: {e}"))?;
    // One atomic rename: a running process keeps serving from its old image.
    std::fs::rename(&staged, exe).map_err(|e| {
        let _ = std::fs::remove_file(&staged);
        format!("cannot replace {}: {e}", exe.display())
    })
}

#[cfg(windows)]
fn swap_over(fresh: &Path, exe: &Path) -> Result<(), String> {
    // Windows locks the running image, so an in-place rename fails. Stage the
    // new binary next to the old one and let the person swap it after exiting.
    let staged = exe.with_extension("new.exe");
    std::fs::copy(fresh, &staged).map_err(|e| cannot_write(exe, &e))?;
    match std::fs::rename(&staged, exe) {
        Ok(()) => Ok(()),
        Err(_) => Err(format!(
            "cannot replace the running binary on Windows: the new release is staged at {}; \
             exit wend and rename it over {}",
            staged.display(),
            exe.display()
        )),
    }
}

/// Compare the archive against its `.sha256` file.
fn check_sha256(archive: &Path, checksum_file: &Path) -> Result<(), String> {
    let text =
        std::fs::read_to_string(checksum_file).map_err(|e| format!("cannot read it: {e}"))?;
    // Both sidecar shapes occur in the wild: `<hash>  <name>` (shasum) and a
    // bare `<HASH>` line (PowerShell Get-FileHash). First whitespace-separated
    // token is the hash either way.
    let want = text
        .split_whitespace()
        .next()
        .ok_or_else(|| "the file is empty".to_string())?;
    let got = sha256_of(archive)?;
    if got.eq_ignore_ascii_case(want) {
        Ok(())
    } else {
        Err("the hash differs".to_string())
    }
}

fn sha256_of(archive: &Path) -> Result<String, String> {
    let bytes = std::fs::read(archive).map_err(|e| format!("cannot read the archive: {e}"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

#[cfg(test)]
mod tests {
    use super::{api_error, fetch_latest_parsing, installer, is_newer_version};
    #[cfg(unix)]
    use super::{install_to, Release};

    #[test]
    fn newer_compares_segment_by_segment() {
        assert!(is_newer_version("0.2.0", "0.1.0"));
        assert!(is_newer_version("0.1.10", "0.1.9"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.1.0", "0.2.0"));
        assert!(!is_newer_version("nightly", "0.1.0"));
    }

    #[test]
    fn the_release_json_yields_a_version_and_an_asset_url() {
        let body = serde_json::json!({
            "tag_name": "v0.2.0",
            "assets": [
                {"name": "wend-aarch64-apple-darwin.tar.gz", "browser_download_url": "https://example.invalid/wend.tgz"},
                {"name": "wend-aarch64-apple-darwin.tar.gz.sha256", "browser_download_url": "https://example.invalid/wend.tgz.sha256"},
            ],
        });
        let release = fetch_latest_parsing(&body, "wend-aarch64-apple-darwin.tar.gz")
            .expect("the fixture is well formed");
        assert_eq!(release.version, "0.2.0");
        assert_eq!(release.asset_url, "https://example.invalid/wend.tgz");
        assert_eq!(
            release.checksum_url,
            "https://example.invalid/wend.tgz.sha256"
        );
    }

    #[test]
    fn a_refused_api_call_names_the_limit_and_the_installer() {
        let said = api_error("curl: (22) The requested URL returned error: 403");
        assert!(said.contains("60 requests") && said.contains(installer()));
        let said = api_error("curl: (6) Could not resolve host: api.github.com");
        assert!(said.starts_with("cannot reach GitHub Releases: curl: (6)"));
    }

    #[test]
    fn a_release_without_the_asset_is_refused() {
        let body = serde_json::json!({"tag_name": "v0.2.0", "assets": []});
        assert!(fetch_latest_parsing(&body, "wend-aarch64-apple-darwin.tar.gz").is_err());
    }

    #[test]
    fn a_release_without_the_checksum_is_refused() {
        let body = serde_json::json!({
            "tag_name": "v0.2.0",
            "assets": [{"name": "wend-x.tar.gz", "browser_download_url": "https://example.invalid/wend.tgz"}],
        });
        assert!(fetch_latest_parsing(&body, "wend-x.tar.gz").is_err());
    }

    #[test]
    fn a_non_version_tag_is_refused() {
        let body = serde_json::json!({"tag_name": "nightly", "assets": []});
        assert!(fetch_latest_parsing(&body, "wend-aarch64-apple-darwin.tar.gz").is_err());
    }

    /// A stand-in release archive: a script answering `--version` the way the
    /// real binary does, packed the way the release workflow packs it.
    #[cfg(unix)]
    fn fake_release(dir: &std::path::Path, reported: &str) -> Release {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("wend");
        std::fs::write(&script, format!("#!/bin/sh\necho \"wend {reported}\"\n")).expect("script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let archive = dir.join("wend-test.tar.gz");
        let status = std::process::Command::new("tar")
            .args(["-czf"])
            .arg(&archive)
            .arg("wend")
            .current_dir(dir)
            .status()
            .expect("tar");
        assert!(status.success());
        let sidecar = dir.join("wend-test.tar.gz.sha256");
        let hash = super::sha256_of(&archive).expect("hash");
        std::fs::write(&sidecar, format!("{hash}  wend-test.tar.gz\n")).expect("sidecar");
        Release {
            version: "9.9.9".to_string(),
            asset_url: format!("file://{}", archive.display()),
            checksum_url: format!("file://{}", sidecar.display()),
        }
    }

    #[test]
    #[cfg(unix)]
    fn install_swaps_the_binary_after_verifying_its_version() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pack = dir.path().join("pack");
        std::fs::create_dir(&pack).expect("pack dir");
        let exe = dir.path().join("wend");
        std::fs::write(&exe, "old binary").expect("old");
        let latest = fake_release(&pack, "9.9.9");
        install_to(&latest, "0.0.0", &exe).expect("install");
        let out = super::output_of(std::process::Command::new(&exe).arg("--version"))
            .expect("run the swapped binary");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "wend 9.9.9",
            "the file at the old path is the new release now"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_download_reporting_the_wrong_version_leaves_the_binary_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pack = dir.path().join("pack");
        std::fs::create_dir(&pack).expect("pack dir");
        let exe = dir.path().join("wend");
        std::fs::write(&exe, "old binary").expect("old");
        let latest = fake_release(&pack, "0.0.0");
        assert!(install_to(&latest, "0.0.0", &exe).is_err());
        assert_eq!(
            std::fs::read(&exe).expect("read"),
            b"old binary",
            "a refused download must not touch the binary in hand"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_download_that_cannot_be_checked_leaves_the_binary_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("wend");
        std::fs::write(&exe, "old binary").expect("old");
        let good = fake_release(dir.path(), "9.9.9");
        std::fs::write(&exe, "old binary").expect("old");
        let other = dir.path().join("other.sha256");
        std::fs::write(&other, "0".repeat(64)).expect("sidecar");
        for sidecar in [other, dir.path().join("gone.sha256")] {
            let latest = Release {
                checksum_url: format!("file://{}", sidecar.display()),
                ..good.clone()
            };
            assert!(install_to(&latest, "0.0.0", &exe).is_err());
            assert_eq!(std::fs::read(&exe).expect("read"), b"old binary");
        }
    }

    #[test]
    #[cfg(unix)]
    fn the_work_folder_is_new_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let work = dir.path().join("work");
        super::private_dir(&work).expect("new");
        let mode = std::fs::metadata(&work).expect("stat").permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert!(super::private_dir(&work).is_err(), "somebody else's folder");
    }

    #[test]
    #[cfg(unix)]
    fn a_command_reads_its_secret_on_stdin() {
        let out = super::output_with_stdin(&mut std::process::Command::new("cat"), b"secret")
            .expect("cat");
        assert_eq!(out.stdout, b"secret");
    }
}
