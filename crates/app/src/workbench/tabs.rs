//! The requests open as tabs above the editor. Opening a request from the
//! sidebar adds its tab, or shows it if it's already open; each
//! workspace remembers its own.

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{ContextMenuExt as _, PopupMenuItem},
};
use gpui_kit::{prelude::*, *};
use rust_i18n::t;

use super::{Main, Workbench};
use crate::theme::request_badge;

/// A tab on the move; also draws itself under the pointer.
#[derive(Clone)]
pub(super) struct TabDrag {
    id: String,
    /// Where the tab was when the drag began: a drop on a tab to its right
    /// lands after that tab, one to its left before it.
    from: usize,
    name: SharedString,
    grab: Point<Pixels>,
}

impl Render for TabDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let label = h_flex()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_md()
            .opacity(0.9)
            .child(self.name.clone());
        div().pl(self.grab.x + px(12.)).pt(self.grab.y + px(8.)).child(label)
    }
}

impl Workbench {
    /// Moves the tab to `to`, the place it takes among the tabs.
    fn move_tab(&mut self, id: &str, to: usize, cx: &mut Context<Self>) {
        let Some(from) = self.tabs.iter().position(|t| t == id) else { return };
        let to = to.min(self.tabs.len() - 1);
        if from != to {
            let tab = self.tabs.remove(from);
            self.tabs.insert(to, tab);
            self.save_tabs();
            cx.notify();
        }
    }

    fn tabs_setting(&self) -> String {
        format!("openTabs:{}", self.data.workspace.id)
    }

    /// The tabs the workspace had open, before checking they still exist.
    pub(super) fn restore_tabs(&mut self) {
        let saved = self.store.setting(&self.tabs_setting()).ok().flatten().unwrap_or_default();
        self.tabs = saved.split(',').filter(|id| !id.is_empty()).map(str::to_owned).collect();
    }

    fn save_tabs(&self) {
        // The first window's tabs are the ones kept.
        if self.secondary {
            return;
        }
        let _ = self.store.set_setting(&self.tabs_setting(), Some(&self.tabs.join(",")));
    }

    /// Adds the request's tab if it isn't open, and scrolls the strip to it.
    pub(super) fn add_tab(&mut self, id: &str) {
        let ix = match self.tabs.iter().position(|t| t == id) {
            Some(ix) => ix,
            None => {
                self.tabs.push(id.to_owned());
                self.save_tabs();
                self.tabs.len() - 1
            }
        };
        self.tab_scroll.scroll_to_item(ix);
    }

    /// Drops the tabs of requests that are gone.
    pub(super) fn prune_tabs(&mut self) {
        let before = self.tabs.len();
        let requests = &self.data.requests;
        self.tabs.retain(|id| requests.iter().any(|r| &r.id == id));
        if self.tabs.len() != before {
            self.save_tabs();
        }
    }

    /// Closes the tab; closing the one showing moves to its neighbour.
    pub(super) fn close_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.tabs.iter().position(|t| t == id) else { return };
        self.tabs.remove(ix);
        self.save_tabs();
        if self.main == Main::Request(id.to_owned()) {
            match self.tabs.get(ix.saturating_sub(1)).or(self.tabs.first()).cloned() {
                Some(next) => self.open(Main::Request(next), window, cx),
                None => {
                    self.main = Main::Empty;
                    let _ = self.store.set_setting("openRequest", None);
                }
            }
        }
        cx.notify();
    }

    /// Closes every tab but `id`'s, or only those to its right, and shows
    /// `id`'s if the one showing went.
    fn close_tabs_around(&mut self, id: &str, only_right: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.tabs.iter().position(|t| t == id) else { return };
        if only_right {
            self.tabs.truncate(ix + 1);
        } else {
            self.tabs.retain(|t| t == id);
        }
        self.save_tabs();
        if matches!(&self.main, Main::Request(open) if !self.tabs.contains(open)) {
            self.open(Main::Request(id.to_owned()), window, cx);
        }
        cx.notify();
    }

    pub(super) fn render_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.tabs.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let (border, primary) = (theme.border, theme.primary);
        let (bar, tab_bg, active_bg) = (theme.tab_bar, theme.tab, theme.tab_active);
        let (fg, active_fg) = (theme.tab_foreground, theme.tab_active_foreground);
        let drop_bg = theme.drop_target;
        let tabs = self.tabs.iter().enumerate().filter_map(|(ix, id)| {
            let request = self.request(id)?;
            let active = self.main == Main::Request(id.clone());
            let (badge, badge_color) = request_badge(request, cx);
            let name = if request.name.is_empty() {
                t!("tabs.untitled").into_owned().to_owned()
            } else {
                request.name.clone()
            };
            let sending = self.in_flight.as_ref().is_some_and(|(rid, _)| rid == id);
            let (open_id, close_id, middle_id) = (id.clone(), id.clone(), id.clone());
            let (this, menu_id, last) = (cx.entity().downgrade(), id.clone(), ix + 1 == self.tabs.len());
            let drag = TabDrag { id: id.clone(), from: ix, name: name.clone().into(), grab: Point::default() };
            Some(
                h_flex()
                    .id(("tab", ix))
                    .flex_none()
                    .h_full()
                    .max_w(px(220.))
                    .pl_3()
                    .pr_1()
                    .gap_1p5()
                    .border_r_1()
                    .border_color(border)
                    .bg(if active { active_bg } else { tab_bg })
                    .text_color(if active { active_fg } else { fg })
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(badge_color)
                            .child(badge),
                    )
                    .child(div().min_w_0().truncate().text_sm().child(name))
                    .child(div().flex_none().w(px(6.)).h(px(6.)).rounded_full().when(sending, |d| d.bg(primary)))
                    .child(
                        Button::new(("close-tab", ix))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .tooltip(t!("keys.close_tab").into_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(&close_id, window, cx);
                            })),
                    )
                    // The active tab's underline.
                    .child(div().absolute().left_0().right_0().bottom_0().h(px(2.)).when(active, |d| d.bg(primary)))
                    .relative()
                    .on_drag(drag, |d, grab, _, cx| cx.new(|_| TabDrag { grab, ..d.clone() }))
                    .drag_over::<TabDrag>(move |style, d, _, _| if d.from == ix { style } else { style.bg(drop_bg) })
                    .on_drop(cx.listener(move |this, d: &TabDrag, _, cx| this.move_tab(&d.id, ix, cx)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.main != Main::Request(open_id.clone()) {
                            this.open(Main::Request(open_id.clone()), window, cx);
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| this.close_tab(&middle_id, window, cx)),
                    )
                    .context_menu(move |menu, _, _| {
                        let item =
                            |label: String, run: fn(&mut Workbench, &str, &mut Window, &mut Context<Workbench>)| {
                                let (this, id) = (this.clone(), menu_id.clone());
                                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                    let _ = this.update(cx, |wb, cx| run(wb, &id, window, cx));
                                })
                            };
                        menu.item(item(t!("common.close").into_owned(), Workbench::close_tab))
                            .item(item(t!("tabs.others").into_owned(), |wb, id, window, cx| {
                                wb.close_tabs_around(id, false, window, cx)
                            }))
                            .item(
                                item(t!("tabs.right").into_owned(), |wb, id, window, cx| {
                                    wb.close_tabs_around(id, true, window, cx)
                                })
                                .disabled(last),
                            )
                            .separator()
                            .item(item(t!("tabs.duplicate").into_owned(), |wb, id, window, cx| {
                                wb.duplicate(Main::Request(id.to_owned()), window, cx)
                            }))
                    }),
            )
        });
        Some(
            h_flex()
                .id("request-tabs-strip")
                .flex_none()
                .h(px(34.))
                .w_full()
                .overflow_x_scroll()
                .track_scroll(&self.tab_scroll)
                .bg(bar)
                .border_b_1()
                .border_color(border)
                .children(tabs)
                // The bar past the last tab: a drop there moves a tab to the end.
                .child(
                    div()
                        .id("tabs-end")
                        .flex_1()
                        .min_w(px(24.))
                        .h_full()
                        .drag_over::<TabDrag>(move |style, _, _, _| style.bg(drop_bg))
                        .on_drop(cx.listener(|this, d: &TabDrag, _, cx| this.move_tab(&d.id, usize::MAX, cx))),
                )
                .into_any_element(),
        )
    }
}
