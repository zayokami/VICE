use std::rc::Rc;

use anyhow::Result;
use gpui_kit::{
    App, AppContext, Task, Window,
    component::input::{CompletionProvider, EditorState, Rope},
};
use lsp_types::{
    CompletionContext, CompletionResponse, InlineCompletionContext, InlineCompletionItem,
    InlineCompletionResponse,
};
use unicode_ident::{is_xid_continue, is_xid_start};

pub(super) fn configure(state: &mut EditorState, language: &'static str) {
    state.lsp_mut().completion_provider = Some(Rc::new(LocalCompletion { language }));
}

struct LocalCompletion {
    language: &'static str,
}

impl CompletionProvider for LocalCompletion {
    fn is_completion_trigger(&self, _: usize, _: &str, _: &mut App) -> bool {
        // GPUI schedules inline hints before consulting this popup trigger.
        false
    }

    fn completions(
        &self,
        _: &Rope,
        _: usize,
        _: CompletionContext,
        _: &mut Window,
        _: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        Task::ready(Ok(CompletionResponse::Array(Vec::new())))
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
    use super::completion_suffix;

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
    fn the_async_completion_popup_never_triggers(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::component::input::CompletionProvider;
        let provider = super::LocalCompletion { language: "json" };
        cx.update(|cx| assert!(!provider.is_completion_trigger(0, "", cx)));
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
