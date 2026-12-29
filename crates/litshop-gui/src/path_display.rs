//! Human-facing Windows path spelling. Never use this helper to derive
//! authority, containment, equality or a canonical storage path.
use std::path::Path;

#[cfg(any(windows, test))]
fn ordinary_segment(segment: &str) -> bool {
    if segment.is_empty()
        || segment.ends_with([' ', '.'])
        || segment
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '|' | '?' | '*'))
    {
        return false;
    }
    // Removing the extended prefix from literal DOS device-name components
    // could change their meaning in a normal Win32 path.
    let base = segment
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

#[cfg(any(windows, test))]
fn ordinary_tail(tail: &str) -> bool {
    let tail = tail.strip_suffix('\\').unwrap_or(tail);
    tail.is_empty() || tail.split('\\').all(ordinary_segment)
}

/// Strip only conventional absolute DOS and UNC spellings. Other verbatim
/// namespaces (Volume{GUID}, GLOBALROOT, devices) are intentionally retained.
#[cfg(any(windows, test))]
fn windows_display(text: &str) -> String {
    let Some(rest) = text.strip_prefix(r"\\?\") else {
        return text.to_owned();
    };
    let bytes = rest.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'\\'
        && ordinary_tail(&rest[3..])
    {
        return rest.to_owned();
    }
    if rest
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("UNC\\"))
    {
        let tail = &rest[4..];
        let mut segments = tail.split('\\');
        if segments.next().is_some_and(ordinary_segment)
            && segments.next().is_some_and(ordinary_segment)
            && ordinary_tail(tail)
        {
            return format!(r"\\{}", tail);
        }
    }
    text.to_owned()
}

/// Visible/copyable text only. Keep the real PathBuf unchanged.
pub(crate) fn visible_text(text: &str) -> String {
    #[cfg(windows)]
    {
        windows_display(text)
    }
    #[cfg(not(windows))]
    {
        text.to_owned()
    }
}

pub(crate) fn visible_path(path: &Path) -> String {
    visible_text(&path.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conventional_windows_paths_are_readable_without_changing_other_namespaces() {
        for (raw, expected) in [
            (r"\\?\E:\yyk\Documents\litshop", r"E:\yyk\Documents\litshop"),
            (r"\\?\c:\", r"c:\"),
            (r"\\?\C:\文献\litshop", r"C:\文献\litshop"),
            (r"\\?\UNC\server\share\litshop", r"\\server\share\litshop"),
            (r"\\?\unc\server\share", r"\\server\share"),
            (r"\\?\Volume{1234}\litshop", r"\\?\Volume{1234}\litshop"),
            (
                r"\\?\GLOBALROOT\Device\HarddiskVolume1",
                r"\\?\GLOBALROOT\Device\HarddiskVolume1",
            ),
            (r"\\.\PhysicalDrive0", r"\\.\PhysicalDrive0"),
            (r"\\?\C:\LPT1\folder", r"\\?\C:\LPT1\folder"),
            (r"\\?\C:\name.\litshop", r"\\?\C:\name.\litshop"),
            (r"\\?\C:\folder\..\litshop", r"\\?\C:\folder\..\litshop"),
            (r"\\?\UNC\server", r"\\?\UNC\server"),
            (r"C:\normal\litshop", r"C:\normal\litshop"),
            ("/tmp/litshop", "/tmp/litshop"),
        ] {
            assert_eq!(windows_display(raw), expected, "{raw}");
        }
    }
    #[test]
    fn visible_path_does_not_mutate_internal_identity() {
        let original = std::path::PathBuf::from(r"\\?\E:\yyk\Documents\litshop");
        let copy = original.clone();
        #[cfg(windows)]
        assert_eq!(visible_path(&original), r"E:\yyk\Documents\litshop");
        #[cfg(not(windows))]
        assert_eq!(visible_path(&original), original.to_string_lossy());
        assert_eq!(original, copy);
    }
}
