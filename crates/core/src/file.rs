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
