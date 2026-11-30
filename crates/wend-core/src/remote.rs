//! Git remote URLs in one canonical form, so the same repository matches
//! whether it was cloned over https or ssh, with or without credentials.
//! Used by the cloud client and server alike.

/// `git@host:owner/repo.git`, `ssh://user@host:22/owner/repo`,
/// `https://user:token@Host/owner/repo/` all become `host/owner/repo`.
/// Credentials and the scheme's default port are dropped (another port stays:
/// `host:8443/owner/repo`), scheme and host lowercased, a trailing `.git` and
/// `/` removed. Anything without a host (a local path) is only trimmed.
/// Idempotent: normalizing a normalized value returns it unchanged. Returns
/// `None` for an empty string.
pub fn normalize(url: &str) -> Option<String> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let (host, port, path) = if let Some((scheme, rest)) = url
        .split_once("://")
        .filter(|(scheme, _)| is_scheme(scheme))
    {
        // scheme://[userinfo@]host[:port]/path
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let (host, port) = split_port(hostport);
        // The scheme's own port says nothing; any other is a different server.
        let default = match scheme.to_ascii_lowercase().as_str() {
            "ssh" | "git+ssh" | "ssh+git" => "22",
            "https" => "443",
            "http" => "80",
            "git" => "9418",
            _ => "",
        };
        (host, port.filter(|p| *p != default), path)
    } else if url.starts_with('[') || is_ported(url) {
        // Already normalized (`[v6][:port]/path`, `host:port/path`): kept
        // exactly, so normalizing twice changes nothing (no second `.git`
        // stripped). Known, accepted ambiguity: a user-less scp remote whose
        // path starts with a numeric directory (`host:2024/repo`) reads as a
        // port.
        return Some(url.to_string());
    } else if let Some((left, path)) = url.split_once(':').filter(|(left, _)| {
        // scp-like `[user@]host:path`, not a Windows drive or a local path.
        left.len() > 1 && !left.contains('/') && !left.contains('\\')
    }) {
        let host = left.rsplit_once('@').map_or(left, |(_, h)| h);
        (host, None, path)
    } else {
        return Some(url.to_string());
    };
    if host.is_empty() {
        return Some(url.to_string());
    }
    let path = path.trim_matches('/');
    let path = path
        .strip_suffix(".git")
        .unwrap_or(path)
        .trim_end_matches('/');
    let host = host.to_ascii_lowercase();
    Some(match port {
        Some(p) => format!("{host}:{p}/{path}"),
        None => format!("{host}/{path}"),
    })
}

/// `host:port` -> (`host`, `Some(port)`); `[v6]:port` too. A part after
/// `:` that is not a number is dropped with it.
fn split_port(hostport: &str) -> (&str, Option<&str>) {
    let tail = hostport.rfind(']').map_or(0, |i| i + 1);
    match hostport[tail..].rfind(':').map(|i| tail + i) {
        Some(i) => {
            let port = &hostport[i + 1..];
            let numeric = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
            (&hostport[..i], numeric.then_some(port))
        }
        None => (hostport, None),
    }
}

/// A URL scheme: a letter, then letters, digits, `+`, `-` or `.`.
fn is_scheme(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
}

/// `host:port/path` with no user: this function's output for a ported URL.
fn is_ported(url: &str) -> bool {
    url.split_once(':').is_some_and(|(left, rest)| {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        !left.is_empty()
            && !left.contains(['/', '\\', '@'])
            && digits > 0
            && rest[digits..].starts_with('/')
    })
}

/// Normalized, sorted and deduplicated; empty entries dropped.
pub fn normalize_set<S: AsRef<str>>(urls: &[S]) -> Vec<String> {
    let mut out: Vec<String> = urls.iter().filter_map(|u| normalize(u.as_ref())).collect();
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_repository_one_form() {
        for url in [
            "git@github.com:Acme/oss.git",
            "ssh://git@github.com/Acme/oss",
            "ssh://git@github.com:22/Acme/oss.git",
            "https://github.com/Acme/oss",
            "https://user:ghp_secret@GitHub.com/Acme/oss.git/",
            "http://github.com/Acme/oss/",
            "git://github.com/Acme/oss.git",
            "  https://github.com/Acme/oss  ",
        ] {
            assert_eq!(
                normalize(url).as_deref(),
                Some("github.com/Acme/oss"),
                "{url}"
            );
        }
    }

    #[test]
    fn different_repositories_stay_different() {
        assert_ne!(
            normalize("git@github.com:acme/oss.git"),
            normalize("git@github.com:acme/oss-enterprise.git")
        );
        assert_ne!(
            normalize("https://gitlab.com/acme/oss"),
            normalize("https://github.com/acme/oss")
        );
    }

    #[test]
    fn a_non_default_port_is_another_server() {
        assert_eq!(
            normalize("https://host:8443/o/r").as_deref(),
            Some("host:8443/o/r")
        );
        assert_ne!(
            normalize("https://host:8443/o/r"),
            normalize("https://host/o/r")
        );
        for same in [
            "https://host:443/o/r",
            "http://host:80/o/r",
            "git://host:9418/o/r",
            "ssh://git@host:22/o/r",
            "git@host:o/r",
        ] {
            assert_eq!(normalize(same).as_deref(), Some("host/o/r"), "{same}");
        }
        assert_eq!(
            normalize("ssh://git@Host:2222/o/r").as_deref(),
            Some("host:2222/o/r")
        );
        assert_eq!(
            normalize("https://[::1]:8443/o/r").as_deref(),
            Some("[::1]:8443/o/r")
        );
        assert_eq!(normalize("https://[::1]/o/r").as_deref(), Some("[::1]/o/r"));
    }

    #[test]
    fn normalizing_twice_changes_nothing() {
        for url in [
            "git@github.com:Acme/oss.git",
            "ssh://git@github.com:22/Acme/oss.git",
            "https://user:ghp_secret@GitHub.com/Acme/oss.git/",
            "git://github.com/Acme/oss.git",
            "https://git.example.com:8443/a/b.git",
            "ssh://git@Host:2222/o/r",
            "https://[::1]:8443/o/r",
            "https://[::1]/o/r",
            "https://[2001:DB8::1]:8443/o/r.git",
            "[2001:db8::1]:8443/o/r",
            "git@host:123/repo",
            "https://h/o/r.git.git",
            "git@h:o/r.git.git",
            "https://h:8443/o/r.git.git",
            "https://[::1]:8443/o/r.git.git",
            "https://[2001:db8::1]/o/r.git.git/",
            "https://hh:abc/o",
            "https://h/a://b",
            "https://h/a@b:1/c",
            "h:8443/o/r.git",
            "https://h",
            "file:///srv/x.git",
            "/srv/git/repo.git",
            "C:\\repos\\x",
            "../sibling",
        ] {
            let once = normalize(url).unwrap();
            assert_eq!(normalize(&once).as_deref(), Some(once.as_str()), "{url}");
        }
        assert_eq!(
            normalize("git.example.com:8443/a/b").as_deref(),
            Some("git.example.com:8443/a/b")
        );
        // With a user it is still an scp path whose first directory is numeric.
        assert_eq!(
            normalize("git@host:123/repo").as_deref(),
            Some("host/123/repo")
        );
    }

    #[test]
    fn local_paths_and_empty() {
        assert_eq!(normalize(""), None);
        assert_eq!(normalize("   "), None);
        assert_eq!(
            normalize("/srv/git/repo.git").as_deref(),
            Some("/srv/git/repo.git")
        );
        assert_eq!(normalize("C:\\repos\\x").as_deref(), Some("C:\\repos\\x"));
        assert_eq!(normalize("../sibling").as_deref(), Some("../sibling"));
    }

    #[test]
    fn sets_are_sorted_and_deduplicated() {
        assert_eq!(
            normalize_set(&[
                "https://github.com/b/r",
                "git@github.com:a/r.git",
                "",
                "git@github.com:b/r"
            ]),
            vec!["github.com/a/r".to_string(), "github.com/b/r".to_string()]
        );
    }
}
