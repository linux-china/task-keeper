use std::io;
use std::path::Path;

/// Read a file written by users, such as a task file. Unlike `std::fs::read_to_string`, the BOM is removed, which is
/// written by some editors on Windows, and hides the first task or is a syntax error. See `decode_text` for encodings.
///
/// It's not necessary for TOML, XML and properties, whose parsers accept the BOM.
pub fn read_text(path: impl AsRef<Path>) -> io::Result<String> {
    match decode_text(std::fs::read(path)?) {
        (text, false) => Ok(text),
        // the same message as `read_to_string`
        (_, true) => Err(io::Error::new(io::ErrorKind::InvalidData, "stream did not contain valid UTF-8")),
    }
}

/// Read a file like `read_text`, or return `default` if it doesn't exist.
///
/// Other errors, such as invalid UTF-8 or no permission, are returned, because the file may have tasks. If it's taken as
/// an empty one, `tk clean` executes `cargo clean` instead of the task.
pub fn read_text_or(path: impl AsRef<Path>, default: &str) -> io::Result<String> {
    match read_text(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(default.to_owned()),
        result => result,
    }
}

/// Decode UTF-8, or UTF-16 with BOM, which is written by `>` of Windows PowerShell. The BOM is removed.
///
/// In other encodings, such as GBK, invalid characters are replaced by U+FFFD, and `true` is returned.
pub fn decode_text(bytes: Vec<u8>) -> (String, bool) {
    let to_u16: fn([u8; 2]) -> u16 = match bytes[..] {
        [0xFF, 0xFE, ..] => u16::from_le_bytes,
        [0xFE, 0xFF, ..] => u16::from_be_bytes,
        _ => return decode_utf8(strip_utf8_bom(&bytes)),
    };
    let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|unit| to_u16([unit[0], unit[1]])).collect();
    match String::from_utf16(&units) {
        Ok(text) => (text, false),
        Err(_) => (String::from_utf16_lossy(&units), true),
    }
}

fn decode_utf8(bytes: &[u8]) -> (String, bool) {
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_owned(), false),
        Err(_) => (String::from_utf8_lossy(bytes).into_owned(), true),
    }
}

/// For files in UTF-8 or any encoding compatible with ASCII, which are parsed as bytes
pub fn strip_utf8_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_text() {
        let text = "# 项目 🚀\n";
        assert_eq!(decode_text(text.into()), (text.to_owned(), false));
        assert_eq!(decode_text(format!("\u{FEFF}{text}").into()), (text.to_owned(), false));
        // U+FFFD written by the user is not an invalid character
        assert_eq!(decode_text("\u{FFFD}".into()), ("\u{FFFD}".to_owned(), false));
        for (bom, to_bytes) in [([0xFF, 0xFE], u16::to_le_bytes as fn(u16) -> [u8; 2]), ([0xFE, 0xFF], u16::to_be_bytes)] {
            let encode = |units: &[u16]| [&bom[..], &units.iter().flat_map(|unit| to_bytes(*unit)).collect::<Vec<u8>>()].concat();
            let units: Vec<u16> = text.encode_utf16().collect();
            assert_eq!(decode_text(encode(&units)), (text.to_owned(), false));
            // a surrogate without the other half
            assert_eq!(decode_text(encode(&[0x61, 0xD83D, 0x62])), ("a\u{FFFD}b".to_owned(), true));
        }
        // `项目` in GBK
        let (text, is_lossy) = decode_text(b"# \xCF\xEE\xC4\xBF\ntext".to_vec());
        assert!(is_lossy && text.starts_with("# \u{FFFD}") && text.ends_with("\ntext"), "{text}");
        assert_eq!(decode_text(vec![]), (String::new(), false));
        assert_eq!(decode_text("\u{FEFF}".into()), (String::new(), false));
    }

    #[test]
    fn test_read_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Procfile");
        for (content, expected) in [
            (&b"web: a"[..], Some("web: a")),
            (b"\xEF\xBB\xBFweb: a", Some("web: a")),
            (b"\xFF\xFEa\0", Some("a")),
            // only the BOM at the beginning, and only one
            ("a\u{FEFF}b".as_bytes(), Some("a\u{FEFF}b")),
            ("\u{FEFF}\u{FEFF}a".as_bytes(), Some("\u{FEFF}a")),
            // the text would be changed
            (b"web: \xCF\xEE", None),
            (b"\xEF\xBB\xBFweb: \xCF\xEE", None),
        ] {
            std::fs::write(&path, content).unwrap();
            assert_eq!(read_text(&path).ok().as_deref(), expected, "{content:?}");
        }
        assert_eq!(read_text(dir.path().join("missing")).unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn test_read_text_or() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package.json");
        assert_eq!(read_text_or(&path, "{}").unwrap(), "{}");
        std::fs::write(&path, "").unwrap();
        assert_eq!(read_text_or(&path, "{}").unwrap(), "");
        std::fs::write(&path, b"{\"author\": \"Ren\xE9\"}").unwrap();
        assert_eq!(read_text_or(&path, "{}").unwrap_err().kind(), io::ErrorKind::InvalidData);
        // it exists, but it can't be read
        assert!(read_text_or(dir.path(), "{}").is_err());
    }
}
