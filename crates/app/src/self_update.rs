//! Putting a newer release in place of the running program, then starting
//! it. The download must match the release's SHA256SUMS and, when this
//! build knows the release key, its signature.

use std::path::{Path, PathBuf};
use std::time::Duration;

use reqlo_core::self_update::{self as su, Asset};

/// Set on the program started after an update, so it waits for this one to
/// let go of the data and says it was updated.
pub const UPDATED_ENV: &str = "REQLO_UPDATED";

/// The Ed25519 public key the release workflow signs with, built in from
/// `REQLO_RELEASE_PUBKEY`. A debug build also takes it from the environment.
fn release_key() -> Option<String> {
    #[cfg(debug_assertions)]
    if let Ok(key) = std::env::var("REQLO_RELEASE_PUBKEY")
        && !key.is_empty()
    {
        return Some(key);
    }
    option_env!("REQLO_RELEASE_PUBKEY").filter(|k| !k.is_empty()).map(str::to_owned)
}

/// The program to replace: this one, or `REQLO_UPDATE_TARGET` in a test.
fn target() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("REQLO_UPDATE_TARGET") {
        return Ok(path.into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(exe.canonicalize().unwrap_or(exe))
}

/// The archive in `release` this machine can install, if any.
pub fn archive_for_this_machine(release: &str) -> Option<Asset> {
    let name = su::asset_name(std::env::consts::OS, std::env::consts::ARCH)?;
    su::assets(release).into_iter().find(|a| a.name == name)
}

/// Whether a package manager put this program where it is (/usr/bin from a
/// .deb or .rpm): it updates it then, not Reqlo.
pub fn package_managed() -> bool {
    cfg!(target_os = "linux") && target().is_ok_and(|p| p.starts_with("/usr") || p.starts_with("/opt"))
}

async fn download(asset: &Asset, what: &str) -> Result<Vec<u8>, String> {
    crate::net::fetch(asset.url.clone(), "application/octet-stream", Duration::from_secs(600))
        .await
        .ok_or_else(|| format!("couldn't download {what}"))
}

pub async fn install(release: &str) -> Result<PathBuf, String> {
    let archive = archive_for_this_machine(release).ok_or("the release has no build for this computer")?;
    let assets = su::assets(release);
    let find = |name: &str| assets.iter().find(|a| a.name == name);
    let sums = find("SHA256SUMS").ok_or("the release has no SHA256SUMS")?;
    let bytes = download(&archive, &archive.name).await?;
    let sums = String::from_utf8_lossy(&download(sums, "SHA256SUMS").await?).into_owned();
    su::check_sum(&sums, &archive.name, &bytes)?;
    if let Some(key) = release_key() {
        let sig_name = format!("{}.sig", archive.name);
        let sig = find(&sig_name).ok_or_else(|| format!("the release has no {sig_name}"))?;
        su::check_signature(&key, &bytes, &download(sig, &sig_name).await?)?;
    }
    let target = target()?;
    tokio::task::spawn_blocking(move || put_in_place(&archive.name, &bytes, &target).map(|()| target))
        .await
        .map_err(|e| e.to_string())?
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => format!("no permission to replace {}", path.display()),
        _ => format!("{}: {e}", path.display()),
    }
}

/// Writes `bin` beside `target` and renames it over: a running program can
/// be replaced that way, and a half-written file never takes its place.
#[cfg(unix)]
fn swap_in(bin: &[u8], target: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    let new = target.with_file_name(".reqlo-update");
    std::fs::write(&new, bin).map_err(io(target))?;
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).map_err(io(&new))?;
    std::fs::rename(&new, target).map_err(io(target))
}

fn put_in_place(archive: &str, bytes: &[u8], target: &Path) -> Result<(), String> {
    if archive.ends_with(".tar.gz") {
        #[cfg(unix)]
        return swap_in(&su::from_tar_gz(bytes, "reqlo")?, target);
    }
    if archive.starts_with("reqlo-windows") {
        // Windows won't overwrite a running program but lets it be renamed.
        let bin = su::from_zip(bytes, "reqlo.exe")?;
        let old = target.with_extension("old.exe");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(target, &old).map_err(io(target))?;
        return std::fs::write(target, bin).map_err(|e| {
            let _ = std::fs::rename(&old, target);
            io(target)(e)
        });
    }
    // macOS: the whole Reqlo.app, so its signature still covers it.
    let app = target.ancestors().nth(3).filter(|a| a.extension().is_some_and(|e| e == "app"));
    let Some(app) = app else {
        #[cfg(unix)]
        return swap_in(&su::from_zip(bytes, "Reqlo.app/Contents/MacOS/reqlo")?, target);
        #[cfg(not(unix))]
        return Err("not a Reqlo.app".into());
    };
    let dir = app.parent().ok_or("Reqlo.app has no folder")?;
    let unpack = dir.join(".reqlo-update");
    let _ = std::fs::remove_dir_all(&unpack);
    su::unzip_to(bytes, &unpack)?;
    let old = app.with_extension("app.old");
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(app, &old).map_err(io(app))?;
    if let Err(e) = std::fs::rename(unpack.join("Reqlo.app"), app) {
        let _ = std::fs::rename(&old, app);
        return Err(io(app)(e));
    }
    let _ = std::fs::remove_dir_all(&old);
    let _ = std::fs::remove_dir_all(&unpack);
    Ok(())
}

/// Starts `program` with the same arguments; the caller quits after.
pub fn relaunch(program: &Path) -> Result<(), String> {
    std::process::Command::new(program)
        .args(std::env::args_os().skip(1))
        .env(UPDATED_ENV, env!("CARGO_PKG_VERSION"))
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

/// After an update: the Windows program it replaced, left beside it.
pub fn clean_up() {
    if cfg!(windows)
        && let Ok(exe) = std::env::current_exe()
    {
        let _ = std::fs::remove_file(exe.with_extension("old.exe"));
    }
}
