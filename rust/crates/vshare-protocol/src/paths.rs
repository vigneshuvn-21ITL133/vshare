/// Turns a peer-supplied relative path into safe path segments, or returns `None`.
/// Rejects absolute paths, drive letters, "..", empty and control-character segments.
/// Accepts "/" and "\" as separators because senders on Windows use "\".
pub fn safe_relative_segments(name: &str) -> Option<Vec<String>> {
    // Lengths are counted in UTF-16 units to match the TypeScript implementation.
    let units = name.encode_utf16().count();
    if units == 0 || units > 512 {
        return None;
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    if name.starts_with('/') || name.starts_with('\\') {
        return None;
    }
    if name.chars().any(|c| (c as u32) <= 0x1f) {
        return None;
    }
    let parts: Vec<String> = name
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();
    if parts.is_empty() || parts.iter().any(|part| part == "." || part == "..") {
        return None;
    }
    Some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_folder_paths_from_either_separator() {
        assert_eq!(safe_relative_segments("a.txt").unwrap(), vec!["a.txt"]);
        assert_eq!(
            safe_relative_segments("Trip/day1/a.txt").unwrap(),
            vec!["Trip", "day1", "a.txt"]
        );
        assert_eq!(
            safe_relative_segments("Trip\\day1\\a.txt").unwrap(),
            vec!["Trip", "day1", "a.txt"]
        );
        assert_eq!(safe_relative_segments("a//b").unwrap(), vec!["a", "b"]);
    }

    #[test]
    fn rejects_traversal_absolute_paths_and_drive_letters() {
        for bad in [
            "",
            "/etc/passwd",
            "\\\\server\\share",
            "C:\\x",
            "c:x",
            "../x",
            "a/../b",
            "a/./b",
            "a\u{0}b",
            "a\tb",
            "/",
            "//",
        ] {
            assert!(
                safe_relative_segments(bad).is_none(),
                "{bad:?} should be rejected"
            );
        }
        assert!(safe_relative_segments(&"a".repeat(513)).is_none());
        assert!(safe_relative_segments(&"a".repeat(512)).is_some());
    }
}
