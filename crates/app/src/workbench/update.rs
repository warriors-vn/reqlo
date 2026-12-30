//! Telling the user once when a newer Reqlo is out. Asks GitHub at most
//! once a day, and never when turned off in Settings.

use super::*;

/// "off" turns the check off.
pub(super) const UPDATE_CHECK_SETTING: &str = "updateCheck";
/// When it last asked, in ms.
const CHECKED_AT_SETTING: &str = "updateCheckedAt";
/// The newest version already told about, so it's told once.
const TOLD_SETTING: &str = "updateTold";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Shared by the update notes, so each replaces the one before.
struct UpdateNote;

const LATEST_URL: &str = "https://api.github.com/repos/warriors-vn/reqlo/releases/latest";

impl Workbench {
    pub(super) fn update_check_on(&self) -> bool {
        self.store.setting(UPDATE_CHECK_SETTING).ok().flatten().as_deref() != Some("off")
    }

    pub(super) fn set_update_check(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.store.set_setting(UPDATE_CHECK_SETTING, (!on).then_some("off"));
        if on {
            self.check_for_update(window, cx);
        }
        cx.notify();
    }

    /// Where to ask. `REQLO_UPDATE_URL` asks somewhere else, such as a local
    /// server in a test; a driven run without it never reaches out.
    fn update_url() -> Option<String> {
        match std::env::var("REQLO_UPDATE_URL") {
            Ok(url) if !url.is_empty() => Some(url),
            _ if std::env::var_os("GPUI_KIT_DRIVER").is_some() => None,
            _ => Some(LATEST_URL.to_owned()),
        }
    }

    /// Settings' "Check now": asks at once, and says what it found even
    /// when there's nothing new or the answer didn't come.
    pub(super) fn check_for_update_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = Self::update_url() else {
            return self.update_failed(window, cx);
        };
        let _ = self.store.set_setting(CHECKED_AT_SETTING, Some(&reqlo_core::now_ms().to_string()));
        window.push_notification(Notification::info(t!("update.checking").into_owned()).id::<UpdateNote>(), cx);
        let answer = self.net.fetch_text(url, "application/vnd.github+json");
        cx.spawn_in(window, async move |this, cx| {
            let body = answer.await.ok().flatten();
            let _ = this.update_in(cx, |this, window, cx| match body {
                Some(body) => this.tell_update(&body, true, window, cx),
                None => this.update_failed(window, cx),
            });
        })
        .detach();
    }

    fn update_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let note = Notification::error(t!("update.failed").into_owned()).id::<UpdateNote>();
        window.push_notification(note, cx);
    }

    pub(super) fn check_for_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.update_check_on() {
            return;
        }
        let Some(url) = Self::update_url() else { return };
        let now = reqlo_core::now_ms();
        let last = self.store.setting(CHECKED_AT_SETTING).ok().flatten().and_then(|v| v.parse::<i64>().ok());
        if last.is_some_and(|at| (0..DAY_MS).contains(&(now - at))) {
            return;
        }
        let _ = self.store.set_setting(CHECKED_AT_SETTING, Some(&now.to_string()));
        let answer = self.net.fetch_text(url, "application/vnd.github+json");
        cx.spawn_in(window, async move |this, cx| {
            let Some(body) = answer.await.ok().flatten() else { return };
            let _ = this.update_in(cx, |this, window, cx| this.tell_update(&body, false, window, cx));
        })
        .detach();
    }

    /// Tells about a newer release once; `asked` (the user checked) tells
    /// again, and says so when there's none.
    fn tell_update(&mut self, body: &str, asked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = env!("CARGO_PKG_VERSION");
        let Some(release) = reqlo_core::update_check::check(current, body) else {
            if asked {
                let message = t!("update.latest", current = current).into_owned();
                window.push_notification(Notification::success(message).id::<UpdateNote>(), cx);
            }
            return;
        };
        let told = self.store.setting(TOLD_SETTING).ok().flatten();
        if !asked && told.is_some_and(|v| !reqlo_core::update_check::newer(&v, &release.version)) {
            return;
        }
        let _ = self.store.set_setting(TOLD_SETTING, Some(&release.version));
        let message = t!("update.available", version = release.version, current = env!("CARGO_PKG_VERSION"));
        let url = release.url;
        let mut note =
            Notification::info(message.into_owned()).title(t!("update.title").into_owned()).id::<UpdateNote>();
        if crate::self_update::archive_for_this_machine(body).is_some() && !crate::self_update::package_managed() {
            let this = cx.entity().downgrade();
            let (body, version) = (body.to_owned(), release.version.clone());
            note = note.action(move |_, _, _| {
                let (this, body, version) = (this.clone(), body.clone(), version.clone());
                Button::new("update-install").small().primary().label(t!("update.install").into_owned()).on_click(
                    move |_, window, cx| {
                        let (body, version) = (body.clone(), version.clone());
                        let _ = this.update(cx, |this, cx| this.install_update(body, version, window, cx));
                    },
                )
            });
        } else if !url.is_empty() {
            note = note.action(move |_, _, _| {
                let url = url.clone();
                Button::new("update-open")
                    .small()
                    .primary()
                    .label(t!("update.open").into_owned())
                    .on_click(move |_, _, cx| open_in_browser(&url, cx))
            });
        }
        window.push_notification(note, cx);
    }

    /// Downloads, checks and puts the release in place, then offers to
    /// start it.
    fn install_update(&mut self, release: String, version: String, window: &mut Window, cx: &mut Context<Self>) {
        let message = t!("update.downloading", version = version).into_owned();
        window.push_notification(Notification::info(message).autohide(false).id::<UpdateNote>(), cx);
        let done = self.net.install_update(release);
        cx.spawn_in(window, async move |_, cx| {
            let result = done.await.unwrap_or_else(|_| Err("stopped".into()));
            let _ = cx.update(|window, cx| {
                let note = match result {
                    Ok(program) => {
                        let message = t!("update.installed", version = version).into_owned();
                        Notification::success(message).autohide(false).action(move |_, _, _| {
                            let program = program.clone();
                            Button::new("update-restart")
                                .small()
                                .primary()
                                .label(t!("update.restart").into_owned())
                                .on_click(move |_, window, cx| match crate::self_update::relaunch(&program) {
                                    Ok(()) => cx.quit(),
                                    Err(error) => {
                                        let message = t!("update.restart_failed", error = error).into_owned();
                                        window.push_notification(Notification::error(message).id::<UpdateNote>(), cx);
                                    }
                                })
                        })
                    }
                    Err(error) => Notification::error(t!("update.install_failed", error = error).into_owned()),
                };
                window.push_notification(note.id::<UpdateNote>(), cx);
            });
        })
        .detach();
    }
}
