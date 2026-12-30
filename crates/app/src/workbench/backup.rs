//! A copy of the whole database once a day, next to it in `backups/`, the
//! last seven kept; any of them brings the workspace back as it was.

use std::path::{Path, PathBuf};

use super::*;

/// "off" turns the daily copy off.
pub(super) const AUTO_BACKUP_SETTING: &str = "autoBackup";
/// How many daily copies are kept.
pub(super) const KEEP: usize = 7;
/// How often it looks whether today's copy is made: the app may stay open
/// past midnight.
const CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(30 * 60);
const PREFIX: &str = "reqlo-";
const SUFFIX: &str = ".db";

/// A daily copy on disk.
#[derive(Clone)]
pub(super) struct Backup {
    pub path: PathBuf,
    /// `2026-12-30`.
    pub day: String,
    pub size: u64,
}

/// The day a copy's file name is for, if it is one.
fn day_of(name: &str) -> Option<&str> {
    let day = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    (day.len() == 10
        && day.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() }))
    .then_some(day)
}

/// The copies in `dir`, newest first.
pub(super) fn list(dir: &Path) -> Vec<Backup> {
    let mut found: Vec<Backup> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let day = day_of(&name)?.to_owned();
            Some(Backup { path: e.path(), day, size: e.metadata().ok()?.len() })
        })
        .collect();
    found.sort_by(|a, b| b.day.cmp(&a.day));
    found
}

/// Makes today's copy of `db` in `dir` unless there is one, then drops all
/// but the newest `KEEP`. The copy is written under another name first, so
/// a half-made one is never listed.
pub(super) fn make(db: &Path, dir: &Path, today: &str) -> std::io::Result<bool> {
    let target = dir.join(format!("{PREFIX}{today}{SUFFIX}"));
    let made = if target.exists() {
        false
    } else {
        std::fs::create_dir_all(dir)?;
        let partial = dir.join(format!(".{PREFIX}{today}-{}.partial", std::process::id()));
        let _ = std::fs::remove_file(&partial);
        Store::backup_file(db, &partial).map_err(std::io::Error::other)?;
        std::fs::rename(&partial, &target)?;
        true
    };
    for old in list(dir).into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(old.path);
    }
    Ok(made)
}

fn today() -> String {
    jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d").to_string()
}

impl Workbench {
    pub(super) fn auto_backup_on(&self) -> bool {
        self.store.setting(AUTO_BACKUP_SETTING).ok().flatten().as_deref() != Some("off")
    }

    /// Where the daily copies go: beside the database.
    pub(super) fn backups_dir(&self) -> Option<PathBuf> {
        Some(self.store.path()?.parent()?.join("backups"))
    }

    pub(super) fn set_auto_backup(&mut self, on: bool, cx: &mut Context<Self>) {
        let _ = self.store.set_setting(AUTO_BACKUP_SETTING, (!on).then_some("off"));
        if on {
            self.backup_due(cx);
        }
        cx.notify();
    }

    pub(super) fn start_backups(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backup_due(cx);
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK_EVERY).await;
                if this.update(cx, |this, cx| this.backup_due(cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Makes today's copy in the background, if it is due.
    fn backup_due(&mut self, cx: &mut Context<Self>) {
        if !self.auto_backup_on() {
            return;
        }
        let (Some(db), Some(dir)) = (self.store.path(), self.backups_dir()) else { return };
        let today = today();
        if dir.join(format!("{PREFIX}{today}{SUFFIX}")).exists() {
            return;
        }
        let task = cx.background_spawn(async move { make(&db, &dir, &today) });
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await {
                eprintln!("reqlo: daily backup not made: {e}");
                return;
            }
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(super) fn confirm_restore_backup(&mut self, backup: Backup, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.close_dialog(cx);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, backup) = (this.clone(), backup.clone());
            alert
                .confirm()
                .title(t!("backup.confirm_title", day = backup.day).into_owned())
                .description(t!("restore.confirm_text").into_owned())
                .ok_text(t!("backup.restore").into_owned())
                .on_ok(move |_, window, cx| {
                    let _ = this.update(cx, |wb, cx| wb.restore_backup(&backup.path, window, cx));
                    true
                })
        });
    }

    /// Brings back this workspace as the copy at `path` has it (the first
    /// workspace there if it has no such one), keeping today's for undo.
    fn restore_backup(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let failed = |why: String| t!("restore.failed", why = why).into_owned();
        let read = self.store.open_backup(path).and_then(|b| {
            let id = match b.export_workspace(&self.data.workspace.id)? {
                Some(_) => self.data.workspace.id.clone(),
                None => b.workspaces()?.first().map(|w| w.id.clone()).unwrap_or_default(),
            };
            b.export_workspace(&id)
        });
        match read {
            Ok(Some(export)) => self.restore_export(export, window, cx),
            Ok(None) => self.notify_error(failed(t!("backup.empty").into_owned()), window, cx),
            Err(e) => self.notify_error(failed(e.to_string()), window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{day_of, list, make};
    use reqlo_store::Store;

    #[test]
    fn keeps_one_a_day_and_the_last_seven() {
        let dir = std::env::temp_dir().join(format!("reqlo-backups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("reqlo.db");
        drop(Store::open(&db).unwrap());
        let backups = dir.join("backups");
        for day in 1..=9 {
            assert!(make(&db, &backups, &format!("2026-12-{day:02}")).unwrap());
        }
        assert!(!make(&db, &backups, "2026-12-09").unwrap(), "one a day");
        std::fs::write(backups.join("notes.txt"), "mine").unwrap();
        let days: Vec<_> = list(&backups).into_iter().map(|b| b.day).collect();
        assert_eq!(
            days,
            ["2026-12-09", "2026-12-08", "2026-12-07", "2026-12-06", "2026-12-05", "2026-12-04", "2026-12-03"]
        );
        assert!(backups.join("notes.txt").exists(), "other files are left alone");
        assert_eq!(day_of("reqlo-2026-1-301.db"), None);
        assert_eq!(day_of(".reqlo-2026-12-30-7.partial"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
