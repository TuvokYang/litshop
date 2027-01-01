//! Convert only an ordinary local absolute Windows drive spelling for mpv.
//! Stripping an extended-path prefix is NOT always semantics preserving:
//! trailing spaces/dots, device names and other namespaces can be reinterpreted
//! by ordinary Win32 path parsing. Reject ambiguous spellings before playback.
//! The actual Windows caller additionally re-canonicalizes and checks equality
//! to the original authorized canonical path; this helper alone grants nothing.

fn ordinary_segment(segment: &str) -> bool {
    if segment.is_empty()
        || segment.ends_with([' ', '.'])
        || segment.chars().any(|c| {
            c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '|' | '?' | '*')
        })
    {
        return false;
    }
    // Device names still have special meaning with extensions or spaces
    // before the extension; the superscript aliases are Win32 device names too.
    let stem = segment
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !["COM", "LPT"].into_iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        })
    })
}

pub(crate) fn ordinary_drive_path(text: &str) -> Result<&str, &'static str> {
    // Only conventional drive paths, whether normal or verbatim. The old
    // refusal of UNC/network paths, device and other namespaces remains.
    let path = text.strip_prefix(r"\\?\").unwrap_or(text);
    let bytes = path.as_bytes();
    if bytes.len() < 4
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || bytes[2] != b'\\'
    {
        return Err("Media playback requires an absolute local drive file path; UNC and device paths are not supported");
    }
    if !path[3..].split('\\').all(ordinary_segment) {
        return Err("Media path cannot be converted to an ordinary Win32 name without ambiguity");
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_drive_spelling_and_unicode_preserved() {
        for (raw, expected) in [
            (r"\\?\C:\文献\我的 clip.mp4", r"C:\文献\我的 clip.mp4"),
            (r"d:\文件\clip.wav", r"d:\文件\clip.wav"),
            (r"\\?\E:\.cache\conifer\clip.mp4", r"E:\.cache\conifer\clip.mp4"),
            (r"C:\COM10\LPT10\movie.mp4", r"C:\COM10\LPT10\movie.mp4"),
        ] {
            assert_eq!(ordinary_drive_path(raw), Ok(expected), "{raw}");
        }
    }

    #[test]
    fn special_namespaces_and_non_absolute_inputs_refused() {
        for raw in [
            r"\\?\UNC\server\share\clip.mp4", r"\\server\share\clip.mp4",
            r"\\?\Volume{deadbeef}\clip.mp4", r"\\.\PhysicalDrive0",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1\clip.mp4",
            r"C:clip.mp4", r"C:\", r"1:\clip.mp4", r".\clip.mp4",
            r"C:/clip.mp4", r"C:\dir\\clip.mp4", r"C:\dir\clip.mp4\",
        ] {
            assert!(ordinary_drive_path(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn literal_extended_names_that_win32_may_reinterpret_refused() {
        for raw in [
            r"\\?\C:\directory.\clip.mp4", r"\\?\C:\directory \clip.mp4",
            r"\\?\C:\directory\..\clip.mp4", r"\\?\C:\.\clip.mp4",
            r"\\?\C:\NUL\clip.mp4", r"\\?\C:\con.txt\clip.mp4",
            r"\\?\C:\AUX .txt\clip.mp4", r"\\?\C:\CONIN$\clip.mp4",
            r"\\?\C:\COM¹\clip.mp4", r"\\?\C:\LPT².txt\clip.mp4",
            r"\\?\C:\clip.mp4:stream", r"\\?\C:\clip.mp4.",
            r"\\?\C:\clip.mp4 ", "C:\\dir\\bad\0clip.mp4",
            "C:\\dir\\bad\nclip.mp4",
        ] {
            assert!(ordinary_drive_path(raw).is_err(), "{raw}");
        }
    }
}
