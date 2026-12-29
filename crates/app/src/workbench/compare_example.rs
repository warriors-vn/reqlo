//! The last response against one of the request's saved examples: what the
//! API does differently now, field by field.

use gpui_kit::component::button::Button;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::compare;
use reqlo_core::model::MockExample;

use super::Workbench;
use crate::history_view::compare::{changes, section};

impl Workbench {
    pub(super) fn compare_with_example(
        &mut self,
        status: u16,
        content_type: &str,
        body: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mock = self.editor.update(cx, |e, cx| e.collect(cx)).mock;
        let mut examples = mock.examples.clone();
        // A mock saved before examples existed is one too.
        if examples.is_empty() && !mock.body.trim().is_empty() {
            examples.push(MockExample {
                name: "Mock".into(),
                status: mock.status,
                content_type: mock.content_type.clone(),
                body: mock.body.clone(),
                ..MockExample::default()
            });
        }
        if examples.is_empty() {
            window.push_notification(
                Notification::warning("No saved example to compare with. Save a response with Save as mock first."),
                cx,
            );
            return;
        }
        let picked = examples.iter().position(|e| e.id == mock.active).unwrap_or(0);
        let view = cx.new(|_| ExampleCompare {
            examples,
            picked,
            status,
            content_type: content_type.to_owned(),
            body: body.to_owned(),
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.title("Compare with an example").w(px(820.)).child(view.clone())
        });
    }
}

struct ExampleCompare {
    examples: Vec<MockExample>,
    picked: usize,
    status: u16,
    content_type: String,
    body: String,
}

impl Render for ExampleCompare {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let example = &self.examples[self.picked];
        let sections = compare::against_example(example, self.status, &self.content_type, &self.body);
        let changed: usize = sections.iter().map(changes).sum();
        let picker = (self.examples.len() > 1).then(|| {
            h_flex().gap_1().flex_wrap().children(self.examples.iter().enumerate().map(|(ix, e)| {
                Button::new(("compare-pick", ix))
                    .xsmall()
                    .outline()
                    .label(e.name.clone())
                    .selected(ix == self.picked)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.picked = ix;
                        cx.notify();
                    }))
            }))
        });
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let summary = if changed == 0 {
            format!("This response matches “{}”.", example.name)
        } else {
            format!(
                "{changed} difference{} from “{}”. The example is on the left, this response on the right.",
                if changed == 1 { "" } else { "s" },
                example.name
            )
        };
        let sections: Vec<AnyElement> = sections.iter().map(|s| section(s, cx)).collect();
        v_flex()
            .gap_2()
            .children(picker)
            .child(div().text_xs().text_color(muted).child(summary))
            .child(v_flex().id("compare-example").max_h(px(520.)).overflow_y_scroll().gap_3().children(sections))
    }
}
