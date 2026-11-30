//! Working directories and shared folders as wend compares them: one parser
//! for the client and the server, so a folder share and a session's folder
//! are always cut the same way.

/// A session's working directory or a shared folder in one canonical form,
/// or `None` when it cannot be trusted as a location:
/// - a Windows path (`C:\x`, `C:/x`, `\\server\share\x`) has backslashes
///   turned into `/` and the drive letter upper-cased;
/// - a POSIX path (`/x`) keeps a backslash as part of a name;
/// - it must be absolute; `.` and `..` segments are refused; repeated and
///   trailing separators are dropped (`/` and `C:/` stay roots).
pub fn normalize_cwd(p: &str) -> Option<String> {
    if p.is_empty() || p.contains('\0') {
        return None;
    }
    let bytes = p.as_bytes();
    let (prefix, rest): (String, String) = if let Some(unc) = p.strip_prefix("\\\\") {
        // UNC: \\server\share\rest; server and share are required.
        let r = unc.replace('\\', "/");
        let mut parts = r.splitn(3, '/');
        let server = parts.next().filter(|s| !s.is_empty())?;
        let share = parts.next().filter(|s| !s.is_empty())?;
        if [server, share].iter().any(|s| *s == "." || *s == "..") {
            return None;
        }
        (
            format!("//{server}/{share}"),
            parts.next().unwrap_or("").to_string(),
        )
    } else if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        let drive = (bytes[0] as char).to_ascii_uppercase();
        (format!("{drive}:"), p[3..].replace('\\', "/"))
    } else {
        // POSIX; anything else is relative, or a bare drive (`C:x`).
        (String::new(), p.strip_prefix('/')?.to_string())
    };
    let mut segments = Vec::new();
    for s in rest.split('/').filter(|s| !s.is_empty()) {
        if s == "." || s == ".." {
            return None;
        }
        segments.push(s);
    }
    Some(if segments.is_empty() && !prefix.starts_with("//") {
        format!("{prefix}/")
    } else {
        let mut out = prefix;
        for s in segments {
            out.push('/');
            out.push_str(s);
        }
        out
    })
}

/// Is `path` the folder itself or below it, by whole components? Both are
/// [`normalize_cwd`] output: `/w/proj` contains `/w/proj/a` but not
/// `/w/project`; on POSIX, `/w/proj\private` is a sibling name, not below.
pub fn folder_contains(folder: &str, path: &str) -> bool {
    match path.strip_prefix(folder) {
        Some("") => true,
        Some(rest) => folder.ends_with('/') || rest.starts_with('/'),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_paths() {
        assert_eq!(normalize_cwd("/w/proj/").as_deref(), Some("/w/proj"));
        assert_eq!(normalize_cwd("/w//proj").as_deref(), Some("/w/proj"));
        assert_eq!(normalize_cwd("/").as_deref(), Some("/"));
        assert_eq!(
            normalize_cwd(r"/w/proj\private").as_deref(),
            Some(r"/w/proj\private")
        );
        for bad in [
            "",
            "w/proj",
            "./w",
            "/w/./proj",
            "/w/../etc",
            "/w/..",
            "~/x",
            "C:x",
        ] {
            assert_eq!(normalize_cwd(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn windows_paths() {
        assert_eq!(
            normalize_cwd(r"c:\Users\Dev\Proj\").as_deref(),
            Some("C:/Users/Dev/Proj")
        );
        assert_eq!(
            normalize_cwd("C:/Users/Dev").as_deref(),
            Some("C:/Users/Dev")
        );
        assert_eq!(normalize_cwd(r"C:\").as_deref(), Some("C:/"));
        assert_eq!(
            normalize_cwd(r"\\srv\share\team\x").as_deref(),
            Some("//srv/share/team/x")
        );
        assert_eq!(
            normalize_cwd(r"\\srv\share").as_deref(),
            Some("//srv/share")
        );
        for bad in [r"\\srv", r"\\srv\\x", r"C:\w\..\x", r"\\..\share\x"] {
            assert_eq!(normalize_cwd(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn containment_is_by_whole_components() {
        assert!(folder_contains("/w/proj", "/w/proj"));
        assert!(folder_contains("/w/proj", "/w/proj/a/b"));
        assert!(!folder_contains("/w/proj", "/w/project"));
        assert!(!folder_contains("/w/proj", r"/w/proj\private"));
        assert!(!folder_contains("/w/proj/a", "/w/proj"));
        assert!(folder_contains("/", "/w"));
        assert!(folder_contains("C:/", "C:/w"));
        assert!(folder_contains("C:/Users/Dev", "C:/Users/Dev/x"));
        assert!(!folder_contains("C:/Users/Dev", "D:/Users/Dev/x"));
        assert!(folder_contains("//srv/share", "//srv/share/x"));
        assert!(!folder_contains("//srv/share", "//srv/shared"));
    }
}
