use std::rc::Rc;

use anyhow::Result;
use gpui_kit::{
    App, AppContext, Task, Window,
    component::input::{CompletionProvider, EditorState, Rope},
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse,
    InlineCompletionContext, InlineCompletionItem, InlineCompletionResponse,
};
use std::collections::HashSet;
use unicode_ident::{is_xid_continue, is_xid_start};

pub(super) fn configure(state: &mut EditorState, language: &'static str) {
    state.lsp_mut().completion_provider = Some(Rc::new(LocalCompletion { language }));
}

struct LocalCompletion {
    language: &'static str,
}

impl CompletionProvider for LocalCompletion {
    fn is_completion_trigger(&self, _: usize, _: &str, _: &mut App) -> bool {
        // The popup is explicit (Ctrl+Alt+Space) so Tab keeps accepting the
        // inline hint instead of being captured by a menu opened while typing.
        false
    }

    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        _: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        Task::ready(Ok(CompletionResponse::Array(completion_items(
            &text.to_string(),
            offset,
            self.language,
        ))))
    }

    fn inline_completion(
        &self,
        text: &Rope,
        offset: usize,
        _: InlineCompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<InlineCompletionResponse>> {
        let text = text.clone();
        let language = self.language;
        cx.background_spawn(async move {
            let text = text.to_string();
            let item = completion_suffix(&text, offset, language).map(|suffix| {
                // Native Tab inserts this text at the caret and ignores item ranges.
                InlineCompletionItem {
                    insert_text: suffix.to_owned(),
                    filter_text: None,
                    range: None,
                    command: None,
                    insert_text_format: None,
                }
            });
            Ok(InlineCompletionResponse::Array(item.into_iter().collect()))
        })
    }
}

fn completion_suffix<'a>(text: &'a str, offset: usize, language: &str) -> Option<&'a str> {
    let (before, after) = text.split_at_checked(offset)?;
    let toml = language == "toml";
    let word_char = |ch| is_xid_continue(ch) || (toml && ch == '-');
    if after.starts_with(word_char) {
        return None;
    }

    let separator = |ch| !word_char(ch);
    let mut previous_words = before.rsplit(separator);
    let prefix = previous_words.next()?;
    if !prefix
        .trim_start_matches('-')
        .starts_with(|ch| ch == '_' || is_xid_start(ch))
    {
        return None;
    }

    // Prefer the most recent matching identifier, then look ahead, then use keywords.
    previous_words
        .chain(after.split(separator))
        .chain(keywords(language).iter().copied())
        .find_map(|word| {
            word.strip_prefix(prefix)
                .filter(|suffix| !suffix.is_empty())
        })
}

/// Document words and language keywords that extend `prefix`, with only the
/// missing suffix in `insert_text` because the popup inserts at the caret.
fn completion_items(text: &str, offset: usize, language: &str) -> Vec<CompletionItem> {
    let Some((before, _)) = text.split_at_checked(offset) else {
        return Vec::new();
    };
    let toml = language == "toml";
    let word_char = |ch: char| is_xid_continue(ch) || (toml && ch == '-');
    let prefix: String = before
        .chars()
        .rev()
        .take_while(|ch| word_char(*ch))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if prefix.chars().count() < 2 {
        return Vec::new();
    }
    if !prefix
        .trim_start_matches('-')
        .starts_with(|ch| ch == '_' || is_xid_start(ch))
    {
        return Vec::new();
    }
    let lower = prefix.to_ascii_lowercase();
    let mut words: Vec<(String, bool)> = Vec::new();
    let mut seen = HashSet::new();
    let mut start = None;
    for (index, ch) in text.char_indices() {
        if word_char(ch) {
            start.get_or_insert(index);
        } else if let Some(word_start) = start.take() {
            push_completion(
                &text[word_start..index],
                &prefix,
                &lower,
                &mut words,
                &mut seen,
                false,
            );
        }
    }
    if let Some(word_start) = start {
        push_completion(
            &text[word_start..],
            &prefix,
            &lower,
            &mut words,
            &mut seen,
            false,
        );
    }
    for keyword in keywords(language) {
        push_completion(keyword, &prefix, &lower, &mut words, &mut seen, true);
    }
    words.sort_by(|left, right| {
        left.0
            .to_ascii_lowercase()
            .cmp(&right.0.to_ascii_lowercase())
            .then_with(|| left.0.cmp(&right.0))
    });
    words.truncate(50);
    words
        .into_iter()
        .map(|(word, keyword)| CompletionItem {
            label: word.clone(),
            kind: Some(if keyword {
                CompletionItemKind::KEYWORD
            } else {
                CompletionItemKind::TEXT
            }),
            sort_text: Some(word.to_ascii_lowercase()),
            filter_text: Some(word.clone()),
            insert_text: Some(word[prefix.len()..].to_owned()),
            text_edit: Some(lsp_types::CompletionTextEdit::Edit(lsp_types::TextEdit {
                range: lsp_types::Range {
                    start: lsp_position(text, offset - prefix.len()),
                    end: lsp_position(text, offset),
                },
                new_text: word.clone(),
            })),
            ..Default::default()
        })
        .collect()
}

/// The editor's LSP positions count characters, not UTF-16 units.
fn lsp_position(text: &str, offset: usize) -> lsp_types::Position {
    let before = &text[..offset];
    let line = before.bytes().filter(|byte| *byte == b'\n').count();
    let line_start = before.rfind('\n').map_or(0, |index| index + 1);
    let character = text[line_start..offset].chars().count();
    lsp_types::Position::new(line as u32, character as u32)
}

fn push_completion(
    word: &str,
    prefix: &str,
    lower_prefix: &str,
    words: &mut Vec<(String, bool)>,
    seen: &mut HashSet<String>,
    keyword: bool,
) {
    if word.len() <= prefix.len() || !word.to_ascii_lowercase().starts_with(lower_prefix) {
        return;
    }
    if !word.is_char_boundary(prefix.len()) {
        return;
    }
    if seen.insert(word.to_ascii_lowercase()) {
        words.push((word.to_owned(), keyword));
    }
}

fn keywords(language: &str) -> &'static [&'static str] {
    match language {
        "json" => &["false", "null", "true"],
        "toml" => &["false", "true", "inf", "nan", "-inf", "-nan"],
        "lua" => &[
            "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto",
            "if", "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until",
            "while",
        ],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::{completion_items, completion_suffix};

    #[test]
    fn searches_preceding_words_then_following_words_then_keywords() {
        let text = "trumpet = 1\ntruck_2 = 2\ntru, trustee";
        let caret = text.find(',').unwrap();
        assert_eq!(completion_suffix(text, caret, "json"), Some("ck_2"));
        assert_eq!(completion_suffix("tru, trustee", 3, "json"), Some("stee"));
        assert_eq!(completion_suffix("tru", 3, "json"), Some("e"));
    }

    #[test]
    fn keywords_follow_the_document_language() {
        for (prefix, language, suffix) in [
            ("nu", "json", Some("ll")),
            ("nu", "toml", None),
            ("fa", "toml", Some("lse")),
            ("-in", "toml", Some("f")),
            ("fun", "lua", Some("ction")),
            ("fun", "text", None),
            ("tru", "text", None),
        ] {
            assert_eq!(completion_suffix(prefix, prefix.len(), language), suffix);
        }
    }

    #[gpui_kit::test]
    fn the_completion_popup_is_manual_only(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::component::input::CompletionProvider;
        let provider = super::LocalCompletion { language: "json" };
        cx.update(|cx| {
            assert!(!provider.is_completion_trigger(0, "t", cx));
            assert!(!provider.is_completion_trigger(0, "_", cx));
        });
    }

    #[test]
    fn completion_items_extend_the_prefix_with_document_words_and_keywords() {
        let text = "truck = 1\ntrumpet = 2\nTRUstone = 3\ntru";
        let items = completion_items(text, text.len(), "json");
        let labels: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["truck", "true", "trumpet", "TRUstone"]);
        assert_eq!(items[0].insert_text.as_deref(), Some("ck"));
        assert_eq!(items[1].insert_text.as_deref(), Some("e"));
        assert_eq!(items[2].insert_text.as_deref(), Some("mpet"));
        assert_eq!(items[3].insert_text.as_deref(), Some("stone"));
        let Some(lsp_types::CompletionTextEdit::Edit(edit)) = &items[3].text_edit else {
            panic!("expected a replacing edit");
        };
        assert_eq!(edit.new_text, "TRUstone");
        assert_eq!(edit.range.start.character, 0);
        assert_eq!(edit.range.end.character, 3);
        assert!(completion_items("truck", 1, "json").is_empty());
        assert!(completion_items("truck = ", 8, "json").is_empty());
    }

    #[test]
    fn only_toml_keeps_hyphens_inside_an_identifier() {
        // A hyphen ends the identifier outside TOML, so the keyword completes.
        assert_eq!(completion_suffix("in-f", 4, "json"), Some("alse"));
        assert_eq!(completion_suffix("in-f", 4, "toml"), None);
    }

    #[test]
    fn preserves_case_underscores_and_toml_key_hyphens() {
        let text = "_Player2 _player1 _P";
        assert_eq!(completion_suffix(text, text.len(), "text"), Some("layer2"));
        let text = "render-mode = 1\nrender-m";
        assert_eq!(completion_suffix(text, text.len(), "toml"), Some("ode"));
        assert_eq!(completion_suffix(text, "render".len(), "toml"), None);
    }

    #[test]
    fn uses_byte_offsets_and_keeps_unicode_identifiers_whole() {
        let text = "🚀 cafe\u{301}猫咪 cafe\u{301}猫!";
        assert_eq!(completion_suffix(text, text.len() - 1, "text"), Some("咪"));
        let before_mark = "🚀 cafe".len();
        assert_eq!(completion_suffix(text, before_mark, "text"), None);
        assert_eq!(completion_suffix(text, text.len() - 2, "text"), None);
        assert_eq!(completion_suffix(text, usize::MAX, "text"), None);
    }

    #[test]
    fn leaves_tab_to_indentation_without_an_insertable_suffix() {
        for (text, caret) in [
            ("", 0),
            ("    ", 4),
            ("true", 0),
            ("tru", 2),
            ("true true", 9),
            ("true_value", 4),
            ("player2", 6),
            ("12345 12", 8),
            ("foo.", 4),
            ("unknown", 7),
        ] {
            assert_eq!(completion_suffix(text, caret, "json"), None, "{text:?}");
        }
    }
}
