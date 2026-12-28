//! File names: the name the CLI and the integration give a new download, the check
//! `DownloadManager.addDownload` makes, and the numbering of a name that is taken.

use std::path::{Path, PathBuf};

/// `link.substringAfterLast("/")`, the name `IntegrationHandlerImp.addDownload` falls back to.
/// It keeps the query and the percent escapes: `/a/file%20name.bin?x=1` gives
/// `file%20name.bin?x=1`, which `is_valid_file_name` then refuses on Windows (Kotlin behavior).
pub fn name_from_link(link: &str) -> String {
    match link.rfind('/') {
        Some(i) => link[i + 1..].to_string(),
        None => link.to_string(),
    }
}

/// `FileNameValidator.isValidFileName`: `File(name).canonicalFile.name == name`.
///
/// Approximated without the JVM: a name passes when the file system keeps it as one path
/// segment unchanged. On Windows that rules out `<>:"/\|?*`, control characters and a trailing
/// dot or space (Windows drops those). Device names such as `CON` are not checked.
pub fn is_valid_file_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if cfg!(windows) {
        if name
            .chars()
            .any(|c| (c as u32) < 32 || "<>:\"/\\|?*".contains(c))
        {
            return false;
        }
        if name.ends_with('.') || name.ends_with(' ') {
            return false;
        }
        true
    } else {
        !name.contains('/') && !name.contains('\0')
    }
}

/// The path as `java.io.File` keeps it (`WinNTFileSystem.normalize`): `\` as the separator,
/// repeated separators as one (a leading `\\` of a UNC path stays), and no trailing separator
/// except after a drive root. The download's folder is written this way.
pub fn java_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let sep = if cfg!(windows) { '\\' } else { '/' };
    let text = if cfg!(windows) {
        text.replace('/', "\\")
    } else {
        text.into_owned()
    };
    let mut out = String::with_capacity(text.len());
    let unc = cfg!(windows) && text.starts_with("\\\\");
    for (i, c) in text.chars().enumerate() {
        if c == sep && out.ends_with(sep) && !(unc && i == 1) {
            continue;
        }
        out.push(c);
    }
    let is_root = out.len() <= 1 || (cfg!(windows) && out.len() == 3 && out.ends_with(":\\"));
    if out.ends_with(sep) && !is_root {
        out.pop();
    }
    PathBuf::from(out)
}

/// `FileNameUtil.getExtensionOrNull`.
pub fn extension(name: &str) -> Option<&str> {
    name.rfind('.')
        .map(|i| &name[i + 1..])
        .filter(|e| !e.is_empty())
}

/// `FileNameUtil.numberedIfExists`: `name`, then `name_1.ext`, `name_2.ext`, ... in `folder`,
/// the first one that `free` accepts. `free` sees the candidate path.
pub fn numbered_if_exists(
    folder: &Path,
    name: &str,
    mut free: impl FnMut(&Path) -> bool,
) -> PathBuf {
    let first = folder.join(name);
    if !first.exists() && free(&first) {
        return first;
    }
    // java.io.File: extension and nameWithoutExtension split at the last dot.
    let (stem, ext) = match name.rfind('.') {
        Some(i) => (&name[..i], &name[i + 1..]),
        None => (name, ""),
    };
    let ext = if ext.is_empty() {
        String::new()
    } else {
        format!(".{ext}")
    };
    let mut counter = 1u64;
    loop {
        let candidate = folder.join(format!("{stem}_{counter}{ext}"));
        if !candidate.exists() && free(&candidate) {
            return candidate;
        }
        counter += 1;
    }
}

/// `HttpUrlUtils.extractNameFromLink`: a `filename` query parameter, else the last non-blank
/// path segment percent-decoded, else the host with dots as underscores.
pub fn extract_name_from_link(link: &str) -> Option<String> {
    let url = url::Url::parse(link).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    if let Some((_, v)) = url
        .query_pairs()
        .find(|(k, _)| k.eq_ignore_ascii_case("filename"))
        && !v.trim().is_empty()
    {
        return Some(v.into_owned());
    }
    let last = url
        .path_segments()
        .and_then(|segments| segments.rev().find(|s| !s.trim().is_empty()))
        .and_then(|s| percent_encoding::percent_decode_str(s).decode_utf8().ok())
        .map(|s| s.into_owned());
    last.or_else(|| url.host_str().map(|h| h.replace('.', "_")))
}

/// `FilenameDecoder.decode`: percent escapes as UTF-8 bytes, `+` kept; `None` for a broken escape
/// (Kotlin throws and its callers take `getOrNull`).
pub fn decode_file_name(encoded: &str) -> Option<String> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = encoded.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// `extractFileNameFromContentDisposition`: `filename*=UTF-8''...` first, else `filename=...`
/// (quoted or not, MIME words decoded), each percent-decoded.
pub fn file_name_from_content_disposition(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    // utf8FileNameRegex: filename\*=UTF-8''(?<fileName>[^;\s]+)(?:; ?|$)
    let key = "filename*=utf-8''";
    let mut from = 0;
    while let Some(at) = lower[from..].find(key) {
        let start = from + at + key.len();
        let end = value[start..]
            .find(|c: char| c == ';' || c.is_whitespace())
            .map_or(value.len(), |e| start + e);
        let rest = &value[end..];
        if end > start
            && (rest.is_empty() || rest.starts_with(';'))
            && let Some(name) = decode_file_name(&value[start..end])
        {
            return Some(name);
        }
        from = from + at + 1;
    }
    ascii_file_name(value, &lower).and_then(|raw| decode_file_name(&decode_mime_words(&raw)))
}

/// asciiFileNameRegex: `filename=(["']?)(?<fileName>.*?[^\\])\1(?:; ?|$)`, case-insensitive,
/// the first place where it matches.
fn ascii_file_name(value: &str, lower: &str) -> Option<String> {
    let chars: Vec<(usize, char)> = value.char_indices().collect();
    let mut from = 0;
    while let Some(at) = lower[from..].find("filename=") {
        let begin = from + at + "filename=".len();
        let pos = chars
            .iter()
            .position(|(i, _)| *i >= begin)
            .unwrap_or(chars.len());
        // The regex tries the quote first, then no quote.
        let quotes: Vec<Option<char>> = match chars.get(pos).map(|c| c.1) {
            Some(q @ ('"' | '\'')) => vec![Some(q), None],
            _ => vec![None],
        };
        for quote in quotes {
            let first = pos + usize::from(quote.is_some());
            // Lazy: the shortest name (at least one char) that ends in a char other than \.
            for last in first..chars.len() {
                if chars[last].1 == '\\' {
                    continue;
                }
                let mut next = last + 1;
                if let Some(q) = quote {
                    if chars.get(next).map(|c| c.1) != Some(q) {
                        continue;
                    }
                    next += 1;
                }
                let tail_ok = next == chars.len() || chars[next].1 == ';';
                if tail_ok {
                    let s = chars[first].0;
                    let e = chars.get(last + 1).map_or(value.len(), |c| c.0);
                    return Some(value[s..e].to_string());
                }
            }
        }
        from = from + at + 1;
    }
    None
}

/// `EmailMimeWordDecoder`: `=?charset?B|Q?text?=` words in UTF-8 or ISO-8859-1; another
/// charset, or text that does not decode, is left as it is.
fn decode_mime_words(input: &str) -> String {
    let mut out = String::new();
    let mut rest = input;
    while let Some(start) = rest.find("=?") {
        out.push_str(&rest[..start]);
        let word = &rest[start..];
        match mime_word(word) {
            Some((text, used)) => {
                out.push_str(&text);
                rest = &word[used..];
            }
            None => {
                out.push_str("=?");
                rest = &word[2..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn mime_word(word: &str) -> Option<(String, usize)> {
    let body = &word[2..];
    let mut parts = body.splitn(3, '?');
    let charset = parts.next().filter(|c| !c.is_empty())?;
    let encoding = parts.next()?;
    let tail = parts.next()?;
    let end = tail.find("?=")?;
    let text = &tail[..end];
    if text.is_empty() || text.contains('?') {
        return None;
    }
    let bytes = match encoding.to_ascii_uppercase().as_str() {
        "B" => base64(text)?,
        "Q" => quoted_printable(text),
        _ => return None,
    };
    let decoded = match charset.to_ascii_lowercase().as_str() {
        "utf-8" | "utf8" => String::from_utf8(bytes).ok()?,
        "iso-8859-1" | "latin1" => bytes.iter().map(|&b| char::from(b)).collect(),
        _ => return None,
    };
    let used = 2 + charset.len() + 1 + encoding.len() + 1 + end + 2;
    Some((decoded, used))
}

fn base64(text: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes().filter(|&c| c != b'=') {
        let v = ALPHABET.iter().position(|&a| a == c)?;
        acc = (acc << 6) | u32::try_from(v).ok()?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xFF).ok()?);
        }
    }
    Some(out)
}

/// `decodeMimeQuotedPrintable`: `=XX` escapes and `_` for a space. Kotlin checks `i + 2 < length`, so an
/// escape at the very end stays as it is; here it is decoded too.
fn quoted_printable(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'=' if i + 3 <= bytes.len() => {
                match text
                    .get(i + 1..i + 3)
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                {
                    Some(b) => {
                        out.push(b);
                        i += 3;
                    }
                    None => {
                        out.push(b'=');
                        i += 1;
                    }
                }
            }
            b'_' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

/// `FileNameUtil.replaceExtension(name, ext, appendIfNotExists = true)`.
pub fn replace_extension(name: &str, new_extension: &str) -> String {
    match name.rfind('.') {
        Some(dot) if dot + 1 < name.len() => format!("{}{new_extension}", &name[..=dot]),
        _ => format!("{name}.{new_extension}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_comes_from_the_raw_link() {
        assert_eq!(name_from_link("http://h/s/range/1048576"), "1048576");
        assert_eq!(
            name_from_link("http://h/s/range/10000/file%20name.bin?x=1"),
            "file%20name.bin?x=1"
        );
        assert_eq!(name_from_link("http://h/s/hls/index.m3u8"), "index.m3u8");
    }

    #[test]
    fn validates_names() {
        assert!(is_valid_file_name("a.bin"));
        assert!(!is_valid_file_name(""));
        assert!(!is_valid_file_name(".."));
        assert!(!is_valid_file_name("a/b"));
        if cfg!(windows) {
            assert!(!is_valid_file_name("file%20name.bin?x=1"));
            assert!(!is_valid_file_name("a."));
        }
    }

    #[test]
    fn extracts_names_like_okhttp() {
        assert_eq!(
            extract_name_from_link("http://h/a/seg0.ts").as_deref(),
            Some("seg0.ts")
        );
        assert_eq!(
            extract_name_from_link("http://h/a/b%20c.ts?filename=x.mp4").as_deref(),
            Some("x.mp4")
        );
        assert_eq!(
            extract_name_from_link("http://h/a/b%20c.ts").as_deref(),
            Some("b c.ts")
        );
        assert_eq!(
            extract_name_from_link("http://www.example.com/").as_deref(),
            Some("www_example_com")
        );
        if cfg!(windows) {
            let p = |s: &str| java_path(Path::new(s)).to_string_lossy().into_owned();
            assert_eq!(p("C:\\a/b\\\\c/"), "C:\\a\\b\\c");
            assert_eq!(p("C:\\"), "C:\\");
            assert_eq!(p("\\\\server\\share\\"), "\\\\server\\share");
        }
        assert_eq!(extension("a.tar.gz"), Some("gz"));
        assert_eq!(extension("a."), None);
    }

    #[test]
    fn content_disposition_names() {
        let f = file_name_from_content_disposition;
        assert_eq!(
            f("attachment; filename=\"a b.zip\"").as_deref(),
            Some("a b.zip")
        );
        assert_eq!(
            f("attachment; filename=plain.bin").as_deref(),
            Some("plain.bin")
        );
        assert_eq!(
            f("attachment; filename='q.txt'; size=3").as_deref(),
            Some("q.txt")
        );
        assert_eq!(
            f("attachment; filename=\"x.bin\"; filename*=UTF-8''%C3%A7%C4%B1.bin").as_deref(),
            Some("çı.bin")
        );
        assert_eq!(
            f("attachment; filename=\"a%20b.zip\"").as_deref(),
            Some("a b.zip")
        );
        assert_eq!(
            f("attachment; filename=\"=?UTF-8?B?w6dpLnR4dA==?=\"").as_deref(),
            Some("çi.txt")
        );
        assert_eq!(
            f("attachment; filename=\"=?ISO-8859-1?Q?caf=E9_x.txt?=\"").as_deref(),
            Some("café x.txt")
        );
        assert_eq!(f("attachment; filename=\"bad%2.bin\""), None);
        assert_eq!(f("inline"), None);
    }

    #[test]
    fn html_extension() {
        assert_eq!(replace_extension("page", "html"), "page.html");
        assert_eq!(replace_extension("page.php", "html"), "page.html");
        assert_eq!(replace_extension("page.", "html"), "page..html");
        assert_eq!(replace_extension("", "html"), ".html");
    }
}
