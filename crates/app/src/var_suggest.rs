//! `{{name}}` completion for a text field: typing `{{` lists the variables
//! the request can use, and Up, Down, Enter, Tab and Escape work the list
//! while it shows.

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, h_flex,
    input::{Enter, Escape, IndentInline, InputEvent, InputState, MoveDown, MoveUp},
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::template::partial_name_at;

use crate::assets::Ph;

/// Where every field finds the variable names it completes, read each
/// time the list opens. The workbench sets it.
pub struct VarSource(pub VarNames);

pub type VarNames = Rc<dyn Fn(&App) -> Vec<String>>;

impl Global for VarSource {}

const MAX_SHOWN: usize = 8;

pub struct VarSuggest {
    input: Entity<InputState>,
    open: Option<Open>,
    _subscription: Subscription,
}

struct Open {
    /// Where the name being typed starts.
    start: usize,
    matches: Vec<String>,
    active: usize,
}

impl VarSuggest {
    pub fn new(input: Entity<InputState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => this.refresh(cx),
            InputEvent::Blur => this.close(cx),
            _ => {}
        });
        Self { input, open: None, _subscription: subscription }
    }

    /// Completion for `input`.
    pub fn attach(input: &Entity<InputState>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self::new(input.clone(), cx))
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.take().is_some() {
            cx.notify();
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = self.input.read(cx);
        let (text, cursor) = (state.value(), state.cursor());
        let names = cx.try_global::<VarSource>().map(|s| s.0.clone());
        let open = names.and_then(|names| {
            let (start, partial) = partial_name_at(&text, cursor)?;
            let query = partial.to_lowercase();
            let mut all = names(cx);
            // Your own variables first; Reqlo's `$` ones after, unless asked for.
            all.sort_by_key(|n| (n.starts_with('$') && !query.starts_with('$'), n.to_lowercase()));
            all.dedup();
            let matches: Vec<_> =
                all.into_iter().filter(|n| n.to_lowercase().contains(&query)).take(MAX_SHOWN).collect();
            (!matches.is_empty()).then_some(Open { start, matches, active: 0 })
        });
        if open.is_some() || self.open.is_some() {
            self.open = open;
            cx.notify();
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.open {
            let n = open.matches.len() as isize;
            open.active = (open.active as isize + by).rem_euclid(n) as usize;
            cx.notify();
        }
    }

    /// Puts the chosen name in place of what was typed of it, closing the
    /// braces unless they already are.
    fn accept(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open.take() else { return };
        let Some(name) = open.matches.get(ix.unwrap_or(open.active)).cloned() else { return };
        self.input.update(cx, |s, cx| {
            let text = s.value();
            let cursor = s.cursor().max(open.start);
            let closed = text[cursor..].starts_with("}}");
            s.set_selected_range(open.start..cursor, cx);
            s.replace(if closed { name.clone() } else { format!("{name}}}}}") }, window, cx);
            if closed {
                let end = open.start + name.len() + 2;
                s.set_selected_range(end..end, cx);
            }
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// `field` with the list under it, taking the keys it needs while open.
    pub fn wrap(this: &Entity<Self>, field: impl IntoElement, cx: &App) -> Div {
        let open = this.read(cx).open.as_ref();
        let shown = open.is_some();
        // Only while the list shows does a key belong to it; otherwise
        // the field gets it as usual.
        let take = move |this: &Entity<Self>, cx: &mut App| shown && this.read(cx).open.is_some();
        let list = open.map(|open| {
            let theme = cx.theme();
            v_flex()
                .id("var-suggest")
                .occlude()
                .mt_1()
                .p_1()
                .min_w(px(220.))
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .shadow_md()
                .children(open.matches.iter().enumerate().map(|(ix, name)| {
                    let active = ix == open.active;
                    h_flex()
                        .id(ix)
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded(theme.radius)
                        .text_sm()
                        .font_family(theme.mono_font_family.clone())
                        .when(active, |el| el.bg(theme.accent).text_color(theme.accent_foreground))
                        .when(!active, |el| el.text_color(theme.muted_foreground))
                        .hover(|el| el.bg(theme.accent))
                        .child(Icon::new(Ph::Braces).small())
                        .child(name.clone())
                        .on_mouse_down(MouseButton::Left, {
                            let this = this.clone();
                            move |_, window, cx| {
                                cx.stop_propagation();
                                window.prevent_default();
                                this.update(cx, |s, cx| s.accept(Some(ix), window, cx));
                            }
                        })
                }))
        });
        div()
            .relative()
            .capture_action({
                let this = this.clone();
                move |_: &MoveDown, _, cx| {
                    if take(&this, cx) {
                        cx.stop_propagation();
                        this.update(cx, |s, cx| s.step(1, cx));
                    }
                }
            })
            .capture_action({
                let this = this.clone();
                move |_: &MoveUp, _, cx| {
                    if take(&this, cx) {
                        cx.stop_propagation();
                        this.update(cx, |s, cx| s.step(-1, cx));
                    }
                }
            })
            .capture_action({
                let this = this.clone();
                move |action: &Enter, window, cx| {
                    if !action.secondary && take(&this, cx) {
                        cx.stop_propagation();
                        this.update(cx, |s, cx| s.accept(None, window, cx));
                    }
                }
            })
            .capture_action({
                let this = this.clone();
                move |_: &IndentInline, window, cx| {
                    if take(&this, cx) {
                        cx.stop_propagation();
                        this.update(cx, |s, cx| s.accept(None, window, cx));
                    }
                }
            })
            .capture_action({
                let this = this.clone();
                move |_: &Escape, _, cx| {
                    if take(&this, cx) {
                        cx.stop_propagation();
                        this.update(cx, |s, cx| s.close(cx));
                    }
                }
            })
            .child(field)
            .when_some(list, |el, list| {
                el.child(div().absolute().top_full().left_0().child(deferred(anchored().snap_to_window().child(list))))
            })
    }
}
