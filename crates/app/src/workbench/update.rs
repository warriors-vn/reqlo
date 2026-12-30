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

    pub(super) fn check_for_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.update_check_on() {
            return;
        }
        // `REQLO_UPDATE_URL` asks somewhere else, such as a local server in a
        // test; a driven run without it never reaches out.
        let url = match std::env::var("REQLO_UPDATE_URL") {
            Ok(url) if !url.is_empty() => url,
            _ if std::env::var_os("GPUI_KIT_DRIVER").is_some() => return,
            _ => LATEST_URL.to_owned(),
        };
        let now = reqlo_core::now_ms();
        let last = self.store.setting(CHECKED_AT_SETTING).ok().flatten().and_then(|v| v.parse::<i64>().ok());
        if last.is_some_and(|at| (0..DAY_MS).contains(&(now - at))) {
            return;
        }
        let _ = self.store.set_setting(CHECKED_AT_SETTING, Some(&now.to_string()));
        let answer = self.net.fetch_text(url, "application/vnd.github+json");
        cx.spawn_in(window, async move |this, cx| {
            let Some(body) = answer.await.ok().flatten() else { return };
            let _ = this.update_in(cx, |this, window, cx| this.tell_update(&body, window, cx));
        })
        .detach();
    }

    fn tell_update(&mut self, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(release) = reqlo_core::update_check::check(env!("CARGO_PKG_VERSION"), body) else { return };
        let told = self.store.setting(TOLD_SETTING).ok().flatten();
        if told.is_some_and(|v| !reqlo_core::update_check::newer(&v, &release.version)) {
            return;
        }
        let _ = self.store.set_setting(TOLD_SETTING, Some(&release.version));
        let message = t!("update.available", version = release.version, current = env!("CARGO_PKG_VERSION"));
        let url = release.url;
        let mut note = Notification::info(message.into_owned()).title(t!("update.title").into_owned());
        if !url.is_empty() {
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
}
