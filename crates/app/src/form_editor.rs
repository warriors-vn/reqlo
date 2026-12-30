//! The multipart form-data table: like the key/value table, but each row is
//! either text or files picked from disk.

use rust_i18n::t;
use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    notification::Notification,
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::file;
use reqlo_core::model::{FormDataKind, FormDataRow, StoredFile, new_id};

use crate::theme::format_bytes;
use crate::var_suggest::VarSuggest;

struct Row {
    id: String,
    enabled: bool,
    kind: FormDataKind,
    key: Entity<InputState>,
    value: Entity<InputState>,
    suggest: [Entity<VarSuggest>; 2],
    files: Vec<StoredFile>,
    content_type: Option<String>,
}

impl Row {
    fn is_blank(&self, cx: &App) -> bool {
        self.key.read(cx).value().is_empty() && self.value.read(cx).value().is_empty() && self.files.is_empty()
    }
}

pub struct FormEditor {
    rows: Vec<Row>,
    _subscriptions: Vec<Subscription>,
}

pub enum FormEvent {
    Changed,
}

impl EventEmitter<FormEvent> for FormEditor {}

impl FormEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self { rows: Vec::new(), _subscriptions: Vec::new() };
        this.set_items(&[], window, cx);
        this
    }

    pub fn set_items(&mut self, items: &[FormDataRow], window: &mut Window, cx: &mut Context<Self>) {
        self.rows.clear();
        self._subscriptions.clear();
        for row in items {
            self.push_row(row.clone(), window, cx);
        }
        self.push_row(FormDataRow::default(), window, cx);
        cx.notify();
    }

    /// The rows as data, without blank ones.
    pub fn items(&self, cx: &App) -> Vec<FormDataRow> {
        self.rows
            .iter()
            .filter(|row| !row.is_blank(cx))
            .map(|row| FormDataRow {
                id: row.id.clone(),
                key: row.key.read(cx).value().to_string(),
                enabled: row.enabled,
                kind: row.kind,
                value: row.value.read(cx).value().to_string(),
                files: row.files.clone(),
                content_type: row.content_type.clone(),
            })
            .collect()
    }

    fn push_row(&mut self, row: FormDataRow, window: &mut Window, cx: &mut Context<Self>) {
        let key = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("form.field").into_owned()).default_value(row.key.clone())
        });
        let value = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("words.value").into_owned()).default_value(row.value.clone())
        });
        for input in [&key, &value] {
            self._subscriptions.push(cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    this.changed(window, cx);
                }
            }));
        }
        let suggest = [VarSuggest::attach(&key, cx), VarSuggest::attach(&value, cx)];
        self.rows.push(Row {
            suggest,
            id: if row.id.is_empty() { new_id() } else { row.id },
            enabled: row.enabled,
            kind: row.kind,
            key,
            value,
            files: row.files,
            content_type: row.content_type,
        });
    }

    /// Keeps a blank row at the bottom and tells the request it changed.
    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rows.last().is_none_or(|row| !row.is_blank(cx) || row.kind == FormDataKind::File) {
            self.push_row(FormDataRow::default(), window, cx);
        }
        cx.emit(FormEvent::Changed);
        cx.notify();
    }

    fn row_mut(&mut self, id: &str) -> Option<&mut Row> {
        self.rows.iter_mut().find(|r| r.id == id)
    }

    fn set_kind(&mut self, id: &str, kind: FormDataKind, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.row_mut(id) {
            row.kind = kind;
            self.changed(window, cx);
        }
    }

    fn choose(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let picked = crate::files::pick(true, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(paths) = picked.await else { return };
            let _ = this.update_in(cx, |this, window, cx| this.add_files(&id, paths, window, cx));
        })
        .detach();
    }

    fn add_files(&mut self, id: &str, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let mut failed = Vec::new();
        let files: Vec<StoredFile> = paths
            .iter()
            .filter_map(|p| file::from_path(p).map_err(|e| failed.push(format!("{}: {e}", p.display()))).ok())
            .collect();
        if let Some(row) = self.row_mut(id) {
            // A field with no name isn't sent; name it after the first file.
            if row.key.read(cx).value().trim().is_empty()
                && let Some(stem) = files.first().and_then(|f| f.name.split('.').next()).filter(|s| !s.is_empty())
            {
                let stem = stem.to_string();
                row.key.update(cx, |s, cx| s.set_value(stem, window, cx));
            }
            // A picked file replaces any that went missing.
            row.files.retain(|f| file::problem(f).is_none());
            row.files.extend(files);
            row.kind = FormDataKind::File;
            self.changed(window, cx);
        }
        if !failed.is_empty() {
            window.push_notification(Notification::error(format!("Couldn't attach {}", failed.join(", "))), cx);
        }
    }

    fn remove_file(&mut self, id: &str, file_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.row_mut(id) {
            row.files.retain(|f| f.id != file_id);
            self.changed(window, cx);
        }
    }

    fn remove(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.rows.retain(|r| r.id != id);
        self.changed(window, cx);
    }

    fn render_files(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (danger, muted, border) = (theme.danger, theme.muted_foreground, theme.border);
        let chips = row.files.iter().map(|f| {
            let problem = file::problem(f);
            let (row_id, file_id) = (row.id.clone(), f.id.clone());
            h_flex()
                .id(SharedString::from(format!("file-{}", f.id)))
                .gap_1()
                .pl_2()
                .rounded_md()
                .border_1()
                .border_color(if problem.is_some() { danger } else { border })
                .text_xs()
                .child(
                    gpui_kit::component::Icon::new(if problem.is_some() {
                        IconName::TriangleAlert
                    } else {
                        IconName::File
                    })
                    .xsmall()
                    .text_color(if problem.is_some() { danger } else { muted }),
                )
                .child(div().max_w(px(220.)).truncate().child(f.name.clone()))
                .child(div().text_color(if problem.is_some() { danger } else { muted }).child(match problem {
                    Some(p) => p.to_string(),
                    None => format_bytes(f.size as usize),
                }))
                .when_some(f.path.clone(), |el, path| {
                    el.tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(path.clone()).build(window, cx)
                    })
                })
                .child(
                    Button::new(SharedString::from(format!("unfile-{}", f.id)))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.remove_file(&row_id, &file_id, window, cx)),
                        ),
                )
        });
        let row_id = row.id.clone();
        h_flex()
            .flex_wrap()
            .gap_1()
            .py_0p5()
            .children(chips)
            .child(
                Button::new(SharedString::from(format!("choose-{}", row.id)))
                    .ghost()
                    .xsmall()
                    .icon(IconName::FolderOpen)
                    .label(if row.files.iter().all(|f| file::problem(f).is_some()) {
                        t!("form.choose").into_owned()
                    } else {
                        t!("certs.add").into_owned()
                    })
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(row_id.clone(), window, cx))),
            )
            .into_any_element()
    }
}

impl Render for FormEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let (drop_bg, drop_edge) = crate::theme::drop_colors(cx);
        let last = self.rows.len().saturating_sub(1);
        let rows: Vec<AnyElement> = self
            .rows
            .iter()
            .enumerate()
            .map(|(ix, row)| {
                let is_blank = ix == last && row.is_blank(cx) && row.kind == FormDataKind::Text;
                let id = row.id.clone();
                let toggle_id = id.clone();
                let next = match row.kind {
                    FormDataKind::Text => FormDataKind::File,
                    FormDataKind::File => FormDataKind::Text,
                };
                let drop_id = id.clone();
                let value = match row.kind {
                    FormDataKind::Text => {
                        VarSuggest::wrap(&row.suggest[1], Input::new(&row.value).small().appearance(false), cx)
                            .into_any_element()
                    }
                    FormDataKind::File => self.render_files(row, cx),
                };
                h_flex()
                    .id(("form-row", ix))
                    .gap_2()
                    .px_1()
                    .py_0p5()
                    .border_t_1()
                    .border_color(border)
                    .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_bg).border_color(drop_edge))
                    .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                        this.add_files(&drop_id, paths.paths().to_vec(), window, cx)
                    }))
                    .child(div().w(px(22.)).child(
                        Checkbox::new(("form-on", ix)).checked(row.enabled).disabled(is_blank).on_click(cx.listener({
                            let id = id.clone();
                            move |this, checked: &bool, _, cx| {
                                if let Some(row) = this.row_mut(&id) {
                                    row.enabled = *checked;
                                    cx.emit(FormEvent::Changed);
                                    cx.notify();
                                }
                            }
                        })),
                    ))
                    .child(
                        VarSuggest::wrap(&row.suggest[0], Input::new(&row.key).small().appearance(false), cx).flex_1(),
                    )
                    .child(
                        div().w(px(56.)).child(
                            Button::new(("form-kind", ix))
                                .ghost()
                                .xsmall()
                                // Tab goes from the key straight to the value, as in the other tables.
                                .tab_stop(false)
                                .label(match row.kind {
                                    FormDataKind::Text => "Text",
                                    FormDataKind::File => "File",
                                })
                                .tooltip(match next {
                                    FormDataKind::Text => t!("form.to_text").into_owned(),
                                    FormDataKind::File => t!("form.to_file").into_owned(),
                                })
                                .on_click(
                                    cx.listener(move |this, _, window, cx| this.set_kind(&toggle_id, next, window, cx)),
                                ),
                        ),
                    )
                    .child(div().flex_1().min_w_0().child(value))
                    .child(div().w(px(28.)).when(!is_blank, |el| {
                        el.child(
                            Button::new(("form-del", ix))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .tooltip(t!("certs.remove").into_owned())
                                .tab_stop(false)
                                .on_click(cx.listener(move |this, _, window, cx| this.remove(&id, window, cx))),
                        )
                    }))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .id("formdata")
            .w_full()
            .child(
                h_flex()
                    .gap_2()
                    .px_1()
                    .pb_1()
                    .text_xs()
                    .text_color(muted)
                    .child(div().w(px(22.)))
                    .child(div().flex_1().child(t!("words.key").into_owned()))
                    .child(div().w(px(56.)).child(t!("auth.type").into_owned()))
                    .child(div().flex_1().child(t!("words.value").into_owned()))
                    .child(div().w(px(28.))),
            )
            .children(rows)
            .child(div().px_1().pt_1().text_xs().text_color(muted).child(t!("form.drop").into_owned()))
    }
}
