//! Installing a newer release in place: which file of the release fits this
//! machine, checking it against the release's SHA256SUMS and signature, and
//! taking the program out of the archive.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;

/// A file attached to a release.
#[derive(Debug, Clone, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
}

/// The files of the release in `body` (GitHub's release JSON).
pub fn assets(body: &str) -> Vec<Asset> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else { return Vec::new() };
    let Some(list) = v.get("assets").and_then(|a| a.as_array()) else { return Vec::new() };
    list.iter()
        .filter_map(|a| {
            let name = a.get("name")?.as_str()?.to_owned();
            let url = a.get("browser_download_url")?.as_str()?.to_owned();
            Some(Asset { name, url })
        })
        .collect()
}

/// The archive the release builds for `os` and `arch` (as in
/// `std::env::consts`), if there is one.
pub fn asset_name(os: &str, arch: &str) -> Option<String> {
    let arch = match (os, arch) {
        ("linux", "x86_64") => "amd64",
        ("windows" | "macos", "x86_64") => "x64",
        (_, "aarch64") => "arm64",
        _ => return None,
    };
    Some(match os {
        "linux" => format!("reqlo-linux-{arch}.tar.gz"),
        "windows" => format!("reqlo-windows-{arch}.zip"),
        "macos" => format!("reqlo-macos-{arch}.zip"),
        _ => return None,
    })
}

/// Whether `bytes` has the checksum `sums` (a SHA256SUMS file) gives `name`.
pub fn check_sum(sums: &str, name: &str, bytes: &[u8]) -> Result<(), String> {
    let want = sums
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, file)| file.trim().trim_start_matches('*') == name)
        .map(|(hash, _)| hash.to_ascii_lowercase())
        .ok_or_else(|| format!("SHA256SUMS has no line for {name}"))?;
    let got: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
    if got == want { Ok(()) } else { Err(format!("{name} doesn't match its checksum")) }
}

/// The 32 bytes of an Ed25519 public key in PEM (`openssl pkey -pubout`).
fn ed25519_key(pem: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect();
    let der = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    // SubjectPublicKeyInfo for Ed25519: a fixed 12-byte prefix, then the key.
    const PREFIX: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];
    (der.len() == 44 && der[..12] == PREFIX).then(|| der[12..].to_vec())
}

/// Whether `sig` is the release key's signature of `bytes` (what
/// `openssl pkeyutl -sign -rawin` makes with an Ed25519 key).
pub fn check_signature(public_key_pem: &str, bytes: &[u8], sig: &[u8]) -> Result<(), String> {
    let key = ed25519_key(public_key_pem).ok_or("the release key isn't an Ed25519 public key")?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(bytes, sig)
        .map_err(|_| "the signature doesn't match the release key".to_owned())
}

/// The file in a .tar.gz whose name ends with `/{file}` (or is `file`).
pub fn from_tar_gz(bytes: &[u8], file: &str) -> Result<Vec<u8>, String> {
    let mut tar = Vec::new();
    flate2::read::GzDecoder::new(bytes).read_to_end(&mut tar).map_err(|e| format!("not a .tar.gz: {e}"))?;
    let field = |h: &[u8]| String::from_utf8_lossy(h.split(|&b| b == 0).next().unwrap_or_default()).into_owned();
    let mut at = 0;
    while at + 512 <= tar.len() {
        let header = &tar[at..at + 512];
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let mut name = field(&header[..100]);
        let prefix = field(&header[345..500]);
        if &header[257..262] == b"ustar" && !prefix.is_empty() {
            name = format!("{prefix}/{name}");
        }
        let size = usize::from_str_radix(field(&header[124..136]).trim(), 8).map_err(|_| "a broken .tar.gz")?;
        let start = at + 512;
        let kind = header[156];
        if (kind == b'0' || kind == 0) && (name == file || name.ends_with(&format!("/{file}"))) {
            return tar.get(start..start + size).map(<[u8]>::to_vec).ok_or_else(|| "a cut-off .tar.gz".into());
        }
        at = start + size.div_ceil(512) * 512;
    }
    Err(format!("the archive has no {file}"))
}

fn open_zip(bytes: &[u8]) -> Result<zip::ZipArchive<std::io::Cursor<&[u8]>>, String> {
    zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("not a .zip: {e}"))
}

/// The file called `file` in a .zip.
pub fn from_zip(bytes: &[u8], file: &str) -> Result<Vec<u8>, String> {
    let mut zip = open_zip(bytes)?;
    let mut entry = zip.by_name(file).map_err(|_| format!("the archive has no {file}"))?;
    let mut out = Vec::new();
    entry.read_to_end(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Unpacks a .zip into `dir`, keeping the Unix permissions it records.
pub fn unzip_to(bytes: &[u8], dir: &Path) -> Result<(), String> {
    let mut zip = open_zip(bytes)?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = entry.enclosed_name() else { return Err("the archive has an unsafe path".into()) };
        let path = dir.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = Vec::new();
        entry.read_to_end(&mut out).map_err(|e| e.to_string())?;
        std::fs::write(&path, out).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o777))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_archive_for_the_machine() {
        assert_eq!(asset_name("linux", "x86_64").as_deref(), Some("reqlo-linux-amd64.tar.gz"));
        assert_eq!(asset_name("linux", "aarch64").as_deref(), Some("reqlo-linux-arm64.tar.gz"));
        assert_eq!(asset_name("windows", "x86_64").as_deref(), Some("reqlo-windows-x64.zip"));
        assert_eq!(asset_name("macos", "aarch64").as_deref(), Some("reqlo-macos-arm64.zip"));
        assert_eq!(asset_name("freebsd", "x86_64"), None);
        let body = r#"{"assets":[{"name":"SHA256SUMS","browser_download_url":"http://x/SHA256SUMS"}]}"#;
        assert_eq!(assets(body), vec![Asset { name: "SHA256SUMS".into(), url: "http://x/SHA256SUMS".into() }]);
    }

    #[test]
    fn checks_the_sum_and_the_signature() {
        let sums = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824  hello.zip\n";
        assert_eq!(check_sum(sums, "hello.zip", b"hello"), Ok(()));
        assert!(check_sum(sums, "hello.zip", b"hullo").is_err());
        assert!(check_sum(sums, "other.zip", b"hello").is_err());

        // Made with: openssl genpkey -algorithm ed25519; pkey -pubout;
        // printf hello | pkeyutl -sign -rawin.
        let key = "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEArSzvfkLV8RWs8fexPVJlxmYINhfVOel/YuacCK+zzy4=\n-----END PUBLIC KEY-----\n";
        let sig = hex(
            "6276556aceebf94f0097368d5ec3c86c33bcabe331e5e49d8f635efbfe277be5da0d894e96f3d19e70d6bbf471a804674b1b176ca0b9f54166273b2691ed5c0e",
        );
        assert_eq!(check_signature(key, b"hello", &sig), Ok(()));
        assert!(check_signature(key, b"hullo", &sig).is_err());
        assert!(check_signature("not a key", b"hello", &sig).is_err());
    }

    #[test]
    fn takes_the_program_out_of_the_archive() {
        use std::io::Write as _;
        let mut header = [0u8; 512];
        header[..23].copy_from_slice(b"reqlo-linux-amd64/reqlo");
        header[124..135].copy_from_slice(b"00000000005");
        header[156] = b'0';
        header[257..262].copy_from_slice(b"ustar");
        let mut tar = header.to_vec();
        tar.extend_from_slice(b"hello");
        tar.resize(512 * 4, 0);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar).unwrap();
        let gz = gz.finish().unwrap();
        assert_eq!(from_tar_gz(&gz, "reqlo"), Ok(b"hello".to_vec()));
        assert!(from_tar_gz(&gz, "reqlo.exe").is_err());

        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file(
            "Reqlo.app/Contents/MacOS/reqlo",
            zip::write::SimpleFileOptions::default().unix_permissions(0o755),
        )
        .unwrap();
        zip.write_all(b"app").unwrap();
        let zip = zip.finish().unwrap().into_inner();
        assert_eq!(from_zip(&zip, "Reqlo.app/Contents/MacOS/reqlo"), Ok(b"app".to_vec()));
        let dir = std::env::temp_dir().join(format!("reqlo-unzip-{}", std::process::id()));
        unzip_to(&zip, &dir).unwrap();
        let bin = dir.join("Reqlo.app/Contents/MacOS/reqlo");
        assert_eq!(std::fs::read(&bin).unwrap(), b"app");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o755);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
}
