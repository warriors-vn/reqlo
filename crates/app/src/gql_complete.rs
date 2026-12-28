//! Field completion in the GraphQL query editor, from the schema the
//! endpoint gave when asked (Fetch schema).

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::input::{CompletionProvider, Rope, RopeExt as _};
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit, Documentation,
    TextEdit,
};
use reqlo_core::graphql_schema::Schema;

/// The schema completion reads, when the open request has one and its body
/// is GraphQL; otherwise none, and the editor suggests nothing.
pub type SharedSchema = Rc<RefCell<Option<Rc<Schema>>>>;

pub struct GqlCompletions {
    pub schema: SharedSchema,
}

impl CompletionProvider for GqlCompletions {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        _: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        let Some(schema) = self.schema.borrow().clone() else {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        };
        let source = text.to_string();
        let (start, suggestions) = schema.complete(&source, offset);
        let range = lsp_types::Range { start: text.offset_to_position(start), end: text.offset_to_position(offset) };
        let items = suggestions
            .into_iter()
            .map(|s| CompletionItem {
                kind: Some(if s.detail == "keyword" { CompletionItemKind::KEYWORD } else { CompletionItemKind::FIELD }),
                filter_text: Some(source[start..offset.min(source.len())].to_owned()),
                detail: Some(s.detail),
                documentation: Some(s.documentation).filter(|d| !d.is_empty()).map(Documentation::String),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text: s.label.clone() })),
                label: s.label,
                ..CompletionItem::default()
            })
            .collect();
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        self.schema.borrow().is_some() && new_text.chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_')
    }
}
