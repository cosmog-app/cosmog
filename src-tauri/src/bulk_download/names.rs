//! Which object keys can be saved under a local folder. Keys come from the server, so a bad
//! one must never reach the filesystem.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// Would leave the chosen folder, or has empty path segments.
    UnsafePath,
    /// Characters or names this system cannot create.
    InvalidName,
    NameTooLong,
    /// Two keys need the same local path.
    NameClash,
    /// Selected file is gone from the bucket.
    Missing,
}

/// Filesystem rules of the machine that saves the files.
#[derive(Debug, Clone, Copy)]
pub struct LocalRules {
    pub windows: bool,
    /// Android replaces these characters with `_` instead of failing.
    pub android: bool,
    pub ignores_case: bool,
}

impl LocalRules {
    pub fn current() -> Self {
        Self {
            windows: cfg!(windows),
            android: cfg!(target_os = "android"),
            ignores_case: cfg!(any(windows, target_os = "macos", target_os = "android")),
        }
    }

    fn fold(&self, rel: &str) -> String {
        if self.ignores_case { rel.to_lowercase() } else { rel.to_string() }
    }
}

const MAX_NAME: usize = 255;
/// Temp files the download worker puts beside the target; the longest one must still fit.
const TEMP_SUFFIXES: [&str; 4] = [".cosmog-part.sparse", ".cosmog-part.etag", ".cosmog-part", ".cosmog-dec"];

pub fn check(rel: &str, rules: LocalRules) -> Option<SkipReason> {
    // Backslash and a drive prefix are refused everywhere: they are paths on Windows.
    if rel.contains('\\') || rel.chars().nth(1) == Some(':') {
        return Some(SkipReason::UnsafePath);
    }
    if rel.split('/').any(|s| s.is_empty() || s == "." || s == "..") {
        return Some(SkipReason::UnsafePath);
    }
    if rel.chars().any(char::is_control) 
        || (rules.windows && rel.split('/').any(bad_on_windows))
        || (rules.android && rel.contains(RESERVED))
    {
        return Some(SkipReason::InvalidName);
    }
    let len = |s: &str| if rules.windows { s.encode_utf16().count() } else { s.len() };
    let mut segs = rel.rsplit('/');
    let file = segs.next().unwrap_or_default();
    if len(file) + TEMP_SUFFIXES[0].len() > MAX_NAME || segs.any(|d| len(d) > MAX_NAME) {
        return Some(SkipReason::NameTooLong);
    }
    None
}

const RESERVED: [char; 7] = ['<', '>', ':', '"', '|', '?', '*'];

fn bad_on_windows(seg: &str) -> bool {
    if seg.contains(RESERVED) || seg.ends_with(['.', ' ']) {
        return true;
    }
    let stem = seg.split('.').next().unwrap_or(seg).trim_end().to_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" => true,
        s => (s.starts_with("COM") || s.starts_with("LPT"))
            && matches!(s[3..].chars().collect::<Vec<_>>()[..], ['1'..='9' | '¹' | '²' | '³']),
    }
}

/// Indexes that cannot be saved beside the others: same path ignoring case, a file whose name is
/// also a folder, or a name the worker uses for another file's temp data. The first key wins.
pub fn clashes(rels: &[&str], rules: LocalRules) -> HashSet<usize> {
    let folded: Vec<String> = rels.iter().map(|r| rules.fold(r)).collect();
    let mut dirs: HashSet<&str> = HashSet::new();
    for f in &folded {
        let mut rest = f.as_str();
        while let Some(i) = rest.rfind('/') {
            rest = &rest[..i];
            if !dirs.insert(rest) {
                break;
            }
        }
    }
    let mut files: HashMap<&str, usize> = HashMap::new();
    let mut out = HashSet::new();
    for (i, f) in folded.iter().enumerate() {
        if dirs.contains(f.as_str()) || files.contains_key(f.as_str()) {
            out.insert(i);
        } else {
            files.insert(f, i);
        }
    }
    for (i, f) in folded.iter().enumerate() {
        if TEMP_SUFFIXES.iter().any(|s| f.strip_suffix(s).is_some_and(|stem| files.contains_key(stem))) {
            out.insert(i);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINUX: LocalRules = LocalRules { windows: false, android: false, ignores_case: false };
    const MAC: LocalRules = LocalRules { windows: false, android: false, ignores_case: true };
    const WINDOWS: LocalRules = LocalRules { windows: true, android: false, ignores_case: true };
    const ANDROID: LocalRules = LocalRules { windows: false, android: true, ignores_case: true };

    #[test]
    fn paths_that_leave_the_folder_are_refused_everywhere() {
        for rel in ["../x", "a/../../x", "/etc/x", "a//b", "a/./b", "..", "", "a/", "..\\x", "a\\..\\x", "C:/x", "C:x"] {
            for rules in [LINUX, MAC, WINDOWS] {
                assert_eq!(check(rel, rules), Some(SkipReason::UnsafePath), "{rel:?}");
            }
        }
    }

    #[test]
    fn ordinary_names_pass() {
        for rel in ["a.txt", "a/b/c.txt", " spaced ", "..hidden", "a..b/c", "日本語.txt", ".env"] {
            assert_eq!(check(rel, LINUX), None, "{rel:?}");
        }
        for rel in ["a.txt", "console.txt", "COM10", "com/x.txt", "LPTx"] {
            assert_eq!(check(rel, WINDOWS), None, "{rel:?}");
        }
    }

    #[test]
    fn windows_only_names_are_refused_only_there() {
        for rel in ["x/a:b.txt", "what?.txt", "CON", "con.txt", "x/nul.tar.gz", "COM1", "lpt9.log", "end.", "end "] {
            assert_eq!(check(rel, WINDOWS), Some(SkipReason::InvalidName), "{rel:?}");
            assert_eq!(check(rel, LINUX), None, "{rel:?}");
        }
        assert_eq!(check("a\nb", LINUX), Some(SkipReason::InvalidName));
        assert_eq!(check("x/what?.txt", ANDROID), Some(SkipReason::InvalidName));
        assert_eq!(check("con.txt", ANDROID), None);
    }

    #[test]
    fn a_name_must_leave_room_for_the_temp_suffix() {
        assert_eq!(check(&"a".repeat(236), LINUX), None);
        assert_eq!(check(&"a".repeat(237), LINUX), Some(SkipReason::NameTooLong));
        // Bytes on Unix, UTF-16 units on Windows.
        assert_eq!(check(&"é".repeat(120), LINUX), Some(SkipReason::NameTooLong));
        assert_eq!(check(&"é".repeat(120), WINDOWS), None);
        assert_eq!(check(&format!("{}/f", "d".repeat(256)), LINUX), Some(SkipReason::NameTooLong));
    }

    #[test]
    fn clashing_paths_keep_the_first_key() {
        let photos = ["Photo.jpg", "photo.jpg"];
        assert!(clashes(&photos, LINUX).is_empty());
        assert_eq!(clashes(&photos, MAC), HashSet::from([1]));
        // A file cannot share its name with a folder; the folder's files win.
        assert_eq!(clashes(&["docs", "docs/a/b.txt"], LINUX), HashSet::from([0]));
        assert_eq!(clashes(&["a.txt", "a.txt.cosmog-part", "b.cosmog-part"], LINUX), HashSet::from([1]));
    }
}
