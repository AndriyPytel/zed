use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub(crate) const SCHEME: &str = "zed-local";
const OPEN_ENDED_RANGE_CHUNK: u64 = 8 * 1024 * 1024;

pub(crate) struct LocalResponse {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl LocalResponse {
    fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }
}

pub(crate) fn url_for(file_name: &str) -> String {
    format!("{SCHEME}://localhost/{}", urlencoding::encode(file_name))
}

pub(crate) fn mime_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Inclusive byte range for a single-range `Range` header, clamped to `len`.
fn parse_range(header: &str, len: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') || len == 0 {
        return None;
    }
    let (start, end) = spec.split_once('-')?;
    let (start, end) = if start.is_empty() {
        let suffix: u64 = end.parse().ok()?;
        (len.saturating_sub(suffix), len - 1)
    } else {
        let start: u64 = start.parse().ok()?;
        let end = match end.parse::<u64>() {
            Ok(end) => end.min(len - 1),
            Err(_) => (start + OPEN_ENDED_RANGE_CHUNK - 1).min(len - 1),
        };
        (start, end)
    };
    (start <= end && start < len).then_some((start, end))
}

/// Serves `request_path` (the URL path) if it resolves to a file inside `root`.
pub(crate) fn respond(root: &Path, request_path: &str, range: Option<&str>) -> LocalResponse {
    let decoded = urlencoding::decode(request_path).unwrap_or_default();
    let relative = decoded.trim_start_matches('/');
    let Ok(root) = root.canonicalize() else {
        return LocalResponse::status(404);
    };
    let Ok(path) = root.join(relative).canonicalize() else {
        return LocalResponse::status(404);
    };
    if !path.starts_with(&root) || !path.is_file() {
        return LocalResponse::status(404);
    }
    let Ok(mut file) = File::open(&path) else {
        return LocalResponse::status(404);
    };
    let Ok(len) = file.metadata().map(|metadata| metadata.len()) else {
        return LocalResponse::status(404);
    };

    let mut headers = vec![
        ("Content-Type", mime_type(&path).to_string()),
        ("Accept-Ranges", "bytes".to_string()),
    ];
    let (status, start, end) = match range {
        Some(range) => match parse_range(range, len) {
            Some((start, end)) => {
                headers.push(("Content-Range", format!("bytes {start}-{end}/{len}")));
                (206, start, end)
            }
            None => {
                headers.push(("Content-Range", format!("bytes */{len}")));
                return LocalResponse {
                    status: 416,
                    headers,
                    body: Vec::new(),
                };
            }
        },
        None => (200, 0, len.saturating_sub(1)),
    };
    let mut body = Vec::new();
    if len > 0
        && (file.seek(SeekFrom::Start(start)).is_err()
            || file.take(end - start + 1).read_to_end(&mut body).is_err())
    {
        return LocalResponse::status(500);
    }
    LocalResponse {
        status,
        headers,
        body,
    }
}

pub(crate) fn root_of(path: &Path) -> Option<(PathBuf, String)> {
    let name = path.file_name()?.to_str()?.to_string();
    Some((path.parent()?.to_path_buf(), name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zed-local-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        dir
    }

    #[test]
    fn mime_types_by_extension() {
        assert_eq!(mime_type(Path::new("a.HTML")), "text/html; charset=utf-8");
        assert_eq!(mime_type(Path::new("a.mp4")), "video/mp4");
        assert_eq!(mime_type(Path::new("a.svg")), "image/svg+xml");
        assert_eq!(mime_type(Path::new("a.bin")), "application/octet-stream");
    }

    #[test]
    fn range_parsing() {
        assert_eq!(parse_range("bytes=0-9", 100), Some((0, 9)));
        assert_eq!(parse_range("bytes=90-", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=50-500", 100), Some((50, 99)));
        assert_eq!(parse_range("bytes=100-", 100), None);
        assert_eq!(parse_range("bytes=0-1,5-6", 100), None);
    }

    #[test]
    fn serves_full_and_partial_content() {
        let dir = temp_dir();
        std::fs::write(dir.join("v.mp4"), b"0123456789").unwrap();

        let full = respond(&dir, "/v.mp4", None);
        assert_eq!((full.status, full.body.as_slice()), (200, &b"0123456789"[..]));

        let partial = respond(&dir, "/v.mp4", Some("bytes=2-4"));
        assert_eq!((partial.status, partial.body.as_slice()), (206, &b"234"[..]));
        assert!(
            partial
                .headers
                .contains(&("Content-Range", "bytes 2-4/10".to_string()))
        );

        assert_eq!(respond(&dir, "/v.mp4", Some("bytes=20-")).status, 416);
    }

    #[test]
    fn only_serves_files_under_root() {
        let dir = temp_dir();
        std::fs::write(dir.join("secret.txt"), b"x").unwrap();
        std::fs::write(dir.join("sub").join("ok.txt"), b"y").unwrap();
        let root = dir.join("sub");

        assert_eq!(respond(&root, "/ok.txt", None).status, 200);
        assert_eq!(respond(&root, "/../secret.txt", None).status, 404);
        assert_eq!(respond(&root, "/%2e%2e/secret.txt", None).status, 404);
        assert_eq!(respond(&root, "/missing.txt", None).status, 404);
    }

    #[test]
    fn url_encodes_file_name() {
        assert_eq!(url_for("my page.html"), "zed-local://localhost/my%20page.html");
    }
}
