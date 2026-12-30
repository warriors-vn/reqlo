//! A slower network than the real one, picked in Settings, for every HTTP
//! request the app sends: to see how an API and the scripts around it cope
//! with 3G or no connection. The sidebar says so while it's on.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{IconName, Sizable as _};
use gpui_kit::{prelude::*, *};
use reqlo_http::Throttle;
use rust_i18n::t;

use super::Workbench;

const SETTING: &str = "networkSpeed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NetSpeed {
    Full,
    Fast3g,
    Slow3g,
    Offline,
}

impl NetSpeed {
    pub const ALL: [NetSpeed; 4] = [NetSpeed::Full, NetSpeed::Fast3g, NetSpeed::Slow3g, NetSpeed::Offline];

    fn key(self) -> &'static str {
        match self {
            NetSpeed::Full => "full",
            NetSpeed::Fast3g => "fast3g",
            NetSpeed::Slow3g => "slow3g",
            NetSpeed::Offline => "offline",
        }
    }

    pub fn label(self) -> String {
        match self {
            NetSpeed::Full => t!("throttle.full").into_owned(),
            NetSpeed::Fast3g => "Fast 3G".to_owned(),
            NetSpeed::Slow3g => "Slow 3G".to_owned(),
            NetSpeed::Offline => t!("throttle.offline").into_owned(),
        }
    }

    /// The same numbers browsers' dev tools use for these.
    fn throttle(self) -> Option<Throttle> {
        match self {
            NetSpeed::Full => None,
            NetSpeed::Fast3g => Some(Throttle {
                latency_ms: 563,
                down_bytes_per_sec: 180_000,
                up_bytes_per_sec: 84_000,
                offline: false,
            }),
            NetSpeed::Slow3g => Some(Throttle {
                latency_ms: 2000,
                down_bytes_per_sec: 50_000,
                up_bytes_per_sec: 50_000,
                offline: false,
            }),
            NetSpeed::Offline => Some(Throttle { offline: true, ..Throttle::default() }),
        }
    }
}

impl Workbench {
    pub(super) fn net_speed(&self) -> NetSpeed {
        let saved = self.store.setting(SETTING).ok().flatten();
        NetSpeed::ALL.into_iter().find(|s| Some(s.key()) == saved.as_deref()).unwrap_or(NetSpeed::Full)
    }

    /// Sends at the saved speed.
    pub(super) fn load_throttle(&mut self) {
        let speed = self.net_speed();
        self.net.set_throttle(speed.throttle());
    }

    pub(super) fn set_net_speed(&mut self, speed: NetSpeed, cx: &mut Context<Self>) {
        let _ = self.store.set_setting(SETTING, (speed != NetSpeed::Full).then_some(speed.key()));
        self.net.set_throttle(speed.throttle());
        cx.notify();
    }

    /// The sidebar's reminder while the network is slowed.
    pub(super) fn throttle_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let speed = self.net_speed();
        (speed != NetSpeed::Full).then(|| {
            Button::new("net-speed")
                .ghost()
                .xsmall()
                .icon(IconName::TriangleAlert)
                .label(speed.label())
                .tooltip(t!("throttle.badge_hint").into_owned())
                .on_click(cx.listener(|this, _, window, cx| this.show_settings(window, cx)))
                .into_any_element()
        })
    }
}
