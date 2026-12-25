//! Files attached to request bodies: made from a path on disk, and checked
//! before a send so a moved or never-attached file is caught in the editor.

use std::path::Path;

use crate::model::{StoredFile, new_id};

/// Points at a file on disk; its bytes are read at send time, so later edits
/// to the file are what gets sent.
pub fn from_path(path: &Path) -> std::io::Result<StoredFile> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a file"));
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let last_modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default();
    Ok(StoredFile {
        id: new_id(),
        mime_type: mime_for(&name).to_string(),
        name,
        size: meta.len(),
        last_modified,
        blob_data: None,
        path: Some(path.to_string_lossy().into_owned()),
    })
}

/// Why a file can't be sent, or `None` when it can.
pub fn problem(file: &StoredFile) -> Option<&'static str> {
    match &file.path {
        Some(path) if !Path::new(path).is_file() => Some("File not found. Choose it again."),
        Some(_) => None,
        None if file.blob_data.is_some() => None,
        None => Some("Not attached. Choose the file."),
    }
}

/// The Content-Type for a file name, by extension; unknown types go as bytes.
pub fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "json" => "application/json",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "csv" => "text/csv",
        "txt" | "log" | "md" => "text/plain",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "yaml" | "yml" => "application/yaml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_file_from_disk() {
        let path = std::env::temp_dir().join(format!("reqlo-file-test-{}.json", new_id()));
        std::fs::write(&path, b"{}").unwrap();
        let file = from_path(&path).unwrap();
        assert_eq!((file.size, file.mime_type.as_str()), (2, "application/json"));
        assert!(file.name.ends_with(".json") && file.last_modified > 0);
        assert_eq!(problem(&file), None);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(problem(&file), Some("File not found. Choose it again."));
        assert!(from_path(&std::env::temp_dir()).is_err());
    }

    #[test]
    fn problems_and_types() {
        assert_eq!(problem(&StoredFile::default()), Some("Not attached. Choose the file."));
        assert_eq!(problem(&StoredFile { blob_data: Some("aGk=".into()), ..StoredFile::default() }), None);
        assert_eq!(mime_for("Photo.JPG"), "image/jpeg");
        assert_eq!(mime_for("archive"), "application/octet-stream");
    }
}

/// What to call a saved response body: the server's Content-Disposition
/// filename when it gave one, else `response` with an extension from its
/// Content-Type. Never a path: anything up to a slash is dropped.
pub fn download_name(content_disposition: Option<&str>, content_type: &str) -> String {
    content_disposition
        .and_then(disposition_filename)
        .map(|name| name.rsplit(['/', '\\']).next().unwrap_or_default().trim().to_owned())
        .filter(|name| !name.is_empty() && name != "." && name != "..")
        .unwrap_or_else(|| format!("response.{}", extension_for(content_type)))
}

fn disposition_filename(header: &str) -> Option<String> {
    let param = |key: &str| {
        header.split(';').map(str::trim).find_map(|part| {
            let (k, v) = part.split_once('=')?;
            k.trim().eq_ignore_ascii_case(key).then(|| v.trim())
        })
    };
    // RFC 5987: charset'language'percent-encoded. A malformed escape falls
    // back to the plain filename rather than failing the save.
    let extended = param("filename*").and_then(|v| {
        let (charset, rest) = v.split_once('\'')?;
        let (_, encoded) = rest.split_once('\'')?;
        let bytes: Vec<u8> = percent_encoding::percent_decode_str(encoded).collect();
        if charset.eq_ignore_ascii_case("utf-8") {
            String::from_utf8(bytes).ok()
        } else {
            Some(bytes.iter().map(|&b| b as char).collect())
        }
    });
    extended.or_else(|| param("filename").map(|v| v.trim_matches('"').to_owned()))
}

fn extension_for(content_type: &str) -> &'static str {
    let ct = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    match ct.as_str() {
        t if t.contains("json") => "json",
        t if t.contains("html") => "html",
        t if t.contains("xml") && !t.contains("svg") => "xml",
        "text/css" => "css",
        "text/csv" => "csv",
        "text/javascript" | "application/javascript" => "js",
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        t if t.starts_with("image/") => "img",
        t if t.starts_with("text/") || t.is_empty() => "txt",
        _ => "bin",
    }
}

#[cfg(test)]
mod download_tests {
    use super::download_name;

    #[test]
    fn names_a_download() {
        assert_eq!(download_name(None, "application/json; charset=utf-8"), "response.json");
        assert_eq!(download_name(None, "image/png"), "response.png");
        assert_eq!(download_name(None, "application/octet-stream"), "response.bin");
        assert_eq!(download_name(None, ""), "response.txt");
        assert_eq!(download_name(Some("attachment; filename=\"report.csv\""), "text/csv"), "report.csv");
        assert_eq!(
            download_name(Some("attachment; filename=\"a.txt\"; filename*=UTF-8''b%C3%A1o%20c%C3%A1o.pdf"), ""),
            "báo cáo.pdf"
        );
        // A malformed escape uses the plain name; a path keeps only its last part.
        assert_eq!(download_name(Some("attachment; filename*=UTF-8''bad%E0%A4%A; filename=ok.txt"), ""), "ok.txt");
        assert_eq!(download_name(Some("attachment; filename=\"../../etc/passwd\""), ""), "passwd");
        assert_eq!(download_name(Some("attachment; filename=\"..\""), "text/plain"), "response.txt");
    }
}
