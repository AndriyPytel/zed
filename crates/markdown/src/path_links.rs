//! Detection of file paths written as plain text in markdown, and the decision
//! how to open them.

use std::{
    io::Read as _,
    ops::Range,
    path::{Path, PathBuf},
};

const LEADING_TRIM: &[char] = &['(', '[', '{', '"', '\'', '`', '«', '“', '„', '‘', '<'];
const TRAILING_TRIM: &[char] = &[
    '.', ',', ';', ':', ')', '!', '?', '\'', '"', '`', '»', '”', '’', ']', '}', '>', '…',
];
const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "avif",
];
const SNIFF_BYTES: usize = 8 * 1024;

/// Byte ranges in `text` of whitespace-separated tokens that look like file
/// paths, with an optional `:line` or `:line:col` suffix. Whether the file
/// exists is left to the caller.
pub fn find_path_candidates(text: &str) -> Vec<Range<usize>> {
    let mut candidates = Vec::new();
    let mut token_start = None;
    for (index, character) in text.char_indices() {
        match (character.is_whitespace(), token_start) {
            (false, None) => token_start = Some(index),
            (true, Some(start)) => {
                candidates.extend(trim_token(text, start..index));
                token_start = None;
            }
            _ => {}
        }
    }
    if let Some(start) = token_start {
        candidates.extend(trim_token(text, start..text.len()));
    }
    candidates
}

fn trim_token(text: &str, range: Range<usize>) -> Option<Range<usize>> {
    let token = &text[range.clone()];
    let trimmed_start = token.trim_start_matches(LEADING_TRIM);
    let start = range.start + (token.len() - trimmed_start.len());
    let trimmed = trimmed_start.trim_end_matches(TRAILING_TRIM);
    let range = start..start + trimmed.len();
    is_path_like(&text[range.clone()]).then_some(range)
}

fn is_path_like(token: &str) -> bool {
    if token.contains("://")
        || token.starts_with("//")
        || token.contains(['@', '|', '*', '?', '<', '>', '=', '\\'])
        || token.chars().any(char::is_control)
    {
        return false;
    }
    let path = strip_position(token);
    let anchored = ["/", "~/", "./", "../"]
        .iter()
        .any(|prefix| path.starts_with(prefix));
    if anchored {
        return path.trim_start_matches(['/', '~', '.']).len() > 0;
    }
    path.contains('/') && !path.starts_with('/') && path.chars().any(char::is_alphanumeric)
}

/// Splits a trailing `:line` / `:line:col` off `text`.
pub fn split_position(text: &str) -> (&str, Option<u32>, Option<u32>) {
    let parse_number = |digits: &str| {
        (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| digits.parse::<u32>().ok())
            .flatten()
    };
    if let Some((rest, last)) = text.rsplit_once(':')
        && let Some(last) = parse_number(last)
    {
        if let Some((path, row)) = rest.rsplit_once(':')
            && let Some(row) = parse_number(row)
        {
            return (path, Some(row), Some(last));
        }
        return (rest, Some(last), None);
    }
    (text, None, None)
}

fn strip_position(text: &str) -> &str {
    split_position(text).0
}

/// Expands a leading `~/`.
pub fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => util::paths::home_dir().join(rest),
        None => PathBuf::from(path),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenTarget {
    /// Open as a tab in Zed.
    Zed,
    /// Open with the default application of the operating system.
    System,
}

/// Directories, binary files and anything Zed has no viewer for go to the system.
pub fn classify_open_target(path: &Path) -> OpenTarget {
    let Ok(metadata) = std::fs::metadata(path) else {
        return OpenTarget::Zed;
    };
    if metadata.is_dir() {
        return OpenTarget::System;
    }
    let is_image = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            IMAGE_EXTENSIONS
                .iter()
                .any(|image| extension.eq_ignore_ascii_case(image))
        });
    if is_image {
        return OpenTarget::Zed;
    }
    let mut buffer = Vec::with_capacity(SNIFF_BYTES);
    let read = std::fs::File::open(path)
        .and_then(|file| file.take(SNIFF_BYTES as u64).read_to_end(&mut buffer));
    if read.is_err() || buffer.contains(&0) {
        return OpenTarget::System;
    }
    match std::str::from_utf8(&buffer) {
        Err(error) if error.error_len().is_some() => OpenTarget::System,
        _ => OpenTarget::Zed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<&str> {
        find_path_candidates(text)
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }

    #[test]
    fn test_anchored_and_relative_paths() {
        assert_eq!(
            found("see /tmp/a.txt, ~/x/y.md and ./z.rs or ../w/v.py"),
            ["/tmp/a.txt", "~/x/y.md", "./z.rs", "../w/v.py"]
        );
        assert_eq!(found("open src/main.rs now"), ["src/main.rs"]);
        assert_eq!(found("dir docs/guide/ ok"), ["docs/guide/"]);
    }

    #[test]
    fn test_positions_and_punctuation() {
        assert_eq!(found("at src/main.rs:42."), ["src/main.rs:42"]);
        assert_eq!(found("(src/main.rs:42:7)"), ["src/main.rs:42:7"]);
        assert_eq!(found("\"/tmp/a.txt\":"), ["/tmp/a.txt"]);
        assert_eq!(found("«/tmp/a.txt»!"), ["/tmp/a.txt"]);
    }

    #[test]
    fn test_ukrainian_text() {
        assert_eq!(
            found("Файл збережено у /tmp/звіт.md, перевірте його."),
            ["/tmp/звіт.md"]
        );
        assert_eq!(found("дивись «docs/нотатки.md:3»."), ["docs/нотатки.md:3"]);
    }

    #[test]
    fn test_rejects_non_paths() {
        assert!(found("https://example.com/a/b.html").is_empty());
        assert!(found("(http://example.com/a.png)").is_empty());
        assert!(found("//cdn.example.com/x.js").is_empty());
        assert!(found("mail me@x.com/a").is_empty());
        assert!(found("main.rs plain words / .").is_empty());
        assert!(found("a=b/c.rs").is_empty());
    }

    #[test]
    fn test_extensionless_slash_tokens_are_left_to_the_resolver() {
        assert_eq!(found("a/b and/or"), ["a/b", "and/or"]);
    }

    #[test]
    fn test_ranges_are_byte_offsets() {
        let text = "ї /a/b.rs";
        let ranges = find_path_candidates(text);
        assert_eq!(&text[ranges[0].clone()], "/a/b.rs");
    }

    #[test]
    fn test_split_position() {
        assert_eq!(split_position("a/b.rs:12:3"), ("a/b.rs", Some(12), Some(3)));
        assert_eq!(split_position("a/b.rs:12"), ("a/b.rs", Some(12), None));
        assert_eq!(split_position("a/b.rs"), ("a/b.rs", None, None));
    }

    #[test]
    fn test_classify_open_target() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        assert_eq!(classify_open_target(&write("a.rs", b"fn main() {}")), OpenTarget::Zed);
        assert_eq!(classify_open_target(&write("u.txt", "привіт".as_bytes())), OpenTarget::Zed);
        assert_eq!(classify_open_target(&write("p.PNG", &[0x89, b'P', 0, 0])), OpenTarget::Zed);
        assert_eq!(classify_open_target(&write("d.pdf", b"%PDF-1.4\0\0")), OpenTarget::System);
        assert_eq!(classify_open_target(&write("x.docx", &[b'P', b'K', 3, 4, 0xff, 0xfe])), OpenTarget::System);
        assert_eq!(classify_open_target(dir.path()), OpenTarget::System);
    }
}
