//! One project per editor. Pass documents obtained from that project's
//! `open_text`. It accepts ordinary UTF-8 files up to 1 MiB, with an optional
//! BOM and consistent LF or CRLF endings. The caller presents open errors
//! alongside the selected asset. All writes go back through the same project.

mod completion;
mod lines;
mod menu;

use crate::i18n::{problem_text, t, tf};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, Selectable, Sizable,
        button::{Button, ButtonVariants},
        input::{
            EditorState, Escape, Input, InputEditsEvent, InputEvent, InputState, RangeDecoration,
            RangeDecorationCollection, RangeDecorationStyle, Replace, Rope, RopeExt, Search,
            TabSize,
        },
        tab::{Tab, TabBar},
    },
    prelude::FluentBuilder as _,
    *,
};
use regex::{Regex, RegexBuilder};
use std::{
    cell::OnceCell,
    collections::HashMap,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};
use vice_core::{Project, TextDocument};

gpui_kit::actions!(
    vice_editor,
    [
        SaveDocument,
        SaveAllDocuments,
        CloseTab,
        CancelClose,
        PreviousTab,
        NextTab,
        GoToLine,
        ToggleComment,
        MoveLineUp,
        MoveLineDown,
        DuplicateLine,
        DeleteLine,
        ToggleSoftWrap,
        ToggleWhitespace,
        SelectNextOccurrence,
        AddCursorAbove,
        AddCursorBelow,
        ShowCompletions,
        FoldAll,
        UnfoldAll,
        SelectLine,
        GoToMatchingBracket,
        GoToEnclosingBracket,
        ExpandSelection,
        ShrinkSelection,
        FindNext,
        FindPrevious,
        JoinLines,
        ToggleFold,
        ToggleLineEndings,
    ]
);

/// Register once after `gpui_kit::init` in the application's startup callback.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-s", SaveDocument, Some("ViceEditor")),
        KeyBinding::new("ctrl-shift-s", SaveAllDocuments, Some("ViceEditor")),
        KeyBinding::new("ctrl-w", CloseTab, Some("ViceEditor")),
        KeyBinding::new("ctrl-pageup", PreviousTab, Some("ViceEditor")),
        KeyBinding::new("ctrl-pagedown", NextTab, Some("ViceEditor")),
        KeyBinding::new("escape", CancelClose, Some("ViceEditorConfirm")),
        KeyBinding::new("ctrl-g", GoToLine, Some("ViceEditor")),
        KeyBinding::new("ctrl-/", ToggleComment, Some("ViceEditor")),
        KeyBinding::new("alt-up", MoveLineUp, Some("ViceEditor")),
        KeyBinding::new("alt-down", MoveLineDown, Some("ViceEditor")),
        KeyBinding::new("ctrl-shift-d", DuplicateLine, Some("ViceEditor")),
        KeyBinding::new("ctrl-shift-k", DeleteLine, Some("ViceEditor")),
        KeyBinding::new("alt-z", ToggleSoftWrap, Some("ViceEditor")),
        KeyBinding::new("ctrl-d", SelectNextOccurrence, Some("ViceEditor")),
        KeyBinding::new("ctrl-alt-up", AddCursorAbove, Some("Input")),
        KeyBinding::new("ctrl-alt-down", AddCursorBelow, Some("Input")),
        KeyBinding::new("ctrl-alt-space", ShowCompletions, Some("ViceEditor")),
        KeyBinding::new("ctrl-k ctrl-0", FoldAll, Some("ViceEditor")),
        KeyBinding::new("ctrl-k ctrl-j", UnfoldAll, Some("ViceEditor")),
        KeyBinding::new("alt-l", SelectLine, Some("ViceEditor")),
        KeyBinding::new("ctrl-m", GoToMatchingBracket, Some("ViceEditor")),
        KeyBinding::new("ctrl-shift-\\", GoToEnclosingBracket, Some("ViceEditor")),
        KeyBinding::new("ctrl-shift-j", JoinLines, Some("ViceEditor")),
        KeyBinding::new("ctrl-k ctrl-l", ToggleFold, Some("ViceEditor")),
        KeyBinding::new("ctrl-shift-down", ExpandSelection, Some("ViceEditor")),
        KeyBinding::new("ctrl-shift-up", ShrinkSelection, Some("ViceEditor")),
        KeyBinding::new("f3", FindNext, Some("ViceEditor")),
        KeyBinding::new("shift-f3", FindPrevious, Some("ViceEditor")),
        KeyBinding::new("ctrl-shift-l", ToggleLineEndings, Some("ViceEditor")),
    ]);
}

/// The project-relative path, emitted once after a successful `Project::save_text`.
pub struct DocumentSaved(pub PathBuf);

fn save_error_message(path: &Path, error: &io::Error) -> String {
    let in_use = || t("editor.in_use");
    let detail = match error.kind() {
        ErrorKind::NotFound => t("editor.moved"),
        // Win32 ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION.
        #[cfg(windows)]
        _ if matches!(error.raw_os_error(), Some(32 | 33)) => in_use(),
        ErrorKind::WouldBlock | ErrorKind::ResourceBusy => in_use(),
        ErrorKind::PermissionDenied if vice_core::Problem::of(error).is_none() => {
            t("editor.denied")
        }
        ErrorKind::ReadOnlyFilesystem => t("editor.read_only_drive"),
        ErrorKind::StorageFull => t("editor.drive_full"),
        // Core supplies English explanations for content, path and baseline checks.
        _ if error.get_ref().is_some() => problem_text(error).into_owned(),
        _ => t("editor.disk_error"),
    };
    tf(
        "editor.save_failed",
        &[("path", &path.display().to_string()), ("detail", &detail)],
    )
}

/// The highlighter for a file. XML-based mod files such as `.meta` use the HTML grammar.
fn document_language(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    match extension.as_str() {
        "json" => "json",
        "toml" => "toml",
        "lua" => "lua",
        "yaml" | "yml" => "yaml",
        "xml" | "meta" | "html" | "htm" => "html",
        _ => "text",
    }
}

/// The file type shown in the status line.
fn document_kind(path: &Path) -> String {
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    match extension.as_str() {
        "json" => "JSON".into(),
        "toml" => "TOML".into(),
        "lua" => "Lua".into(),
        "yaml" | "yml" => "YAML".into(),
        "xml" | "meta" => "XML".into(),
        "html" | "htm" => "HTML".into(),
        "ini" => "INI".into(),
        _ => t("editor.plain_text"),
    }
}

/// Editor display options shared by every tab and saved with the preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewOptions {
    pub soft_wrap: bool,
    pub whitespace: bool,
}

/// Emitted when the user changes a display option, so the shell can save it.
pub struct ViewOptionsChanged(pub ViewOptions);

/// The Go to Line field at the bottom of the editor.
struct LinePrompt {
    input: Entity<InputState>,
    error: Option<String>,
    _events: Subscription,
}

/// Find and replace in the active document. The editor's built-in matcher
/// supplies literal highlights; whole-word and regex modes are computed here
/// and painted with range decorations.
pub struct SearchBar {
    query: Entity<InputState>,
    replace: Entity<InputState>,
    replace_mode: bool,
    case_insensitive: bool,
    mode: SearchMode,
    matches: Vec<std::ops::Range<usize>>,
    current: Option<usize>,
    /// Restrict matches to this byte range when set.
    scope: Option<std::ops::Range<usize>>,
    decorations: Option<RangeDecorationCollection>,
    regex: Option<Regex>,
    error: Option<String>,
    history_index: Option<usize>,
    history_draft: String,
    _query_events: Subscription,
    _replace_events: Subscription,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchMode {
    Literal,
    WholeWord,
    Regex,
}

const MAX_SEARCH_MATCHES: usize = 5_000;

/// Build the matcher for every mode. Literal queries are escaped, whole-word
/// queries add word boundaries, and regex queries are compiled as written.
fn search_pattern(
    mode: SearchMode,
    query: &str,
    case_insensitive: bool,
) -> Result<Option<Regex>, String> {
    if query.is_empty() {
        return Ok(None);
    }
    let pattern;
    let mut builder = match mode {
        SearchMode::Literal => RegexBuilder::new(&regex::escape(query)),
        SearchMode::WholeWord => {
            pattern = format!(r"\b(?:{})\b", regex::escape(query));
            RegexBuilder::new(&pattern)
        }
        SearchMode::Regex => RegexBuilder::new(query),
    };
    builder.case_insensitive(case_insensitive);
    builder.build().map(Some).map_err(|error| error.to_string())
}

fn ranges_from_regex(regex: &Regex, text: &str) -> Vec<std::ops::Range<usize>> {
    ranges_from_regex_with_limit(regex, text, Some(MAX_SEARCH_MATCHES))
}

fn ranges_from_regex_with_limit(
    regex: &Regex,
    text: &str,
    limit: Option<usize>,
) -> Vec<std::ops::Range<usize>> {
    let mut matches = Vec::new();
    for found in regex.find_iter(text) {
        // Zero-length matches are valid for `^`, `$`, `\b`, and `a*`; the
        // regex iterator advances them, so replacing them terminates.
        matches.push(found.start()..found.end());
        if limit.is_some_and(|limit| matches.len() >= limit) {
            break;
        }
    }
    matches
}

/// Whole-word and regex matches in UTF-8 byte offsets. Literal mode is handled
/// by the editor's own matcher, so it returns no ranges here.
#[cfg(test)]
fn search_matches_for(
    text: &str,
    mode: SearchMode,
    query: &str,
    case_insensitive: bool,
) -> Result<Vec<std::ops::Range<usize>>, String> {
    Ok(search_pattern(mode, query, case_insensitive)?
        .map(|regex| ranges_from_regex(&regex, text))
        .unwrap_or_default())
}

/// Expand `$1`/`${name}` in Regex mode. Other modes keep the replacement literal.
fn expand_replacement(
    regex: Option<&Regex>,
    text: &str,
    range: &std::ops::Range<usize>,
    replacement: &str,
) -> String {
    if let Some(regex) = regex
        && let Some(captures) = regex.captures_at(text, range.start)
        && captures.get(0).is_some_and(|whole| whole.range() == *range)
    {
        let mut expanded = String::new();
        captures.expand(replacement, &mut expanded);
        return expanded;
    }
    replacement.to_owned()
}

fn current_selection_range(
    state: impl std::ops::Deref<Target = EditorState>,
) -> Option<std::ops::Range<usize>> {
    let state = state.deref();
    let selected = state.selected_text().to_string();
    if selected.is_empty() {
        return None;
    }
    let bytes = selected.len();
    let cursor = state.cursor();
    Some(if state.is_selection_reversed() {
        cursor..cursor + bytes
    } else {
        cursor.saturating_sub(bytes)..cursor
    })
}

/// Pick indentation from the file itself, as a code editor should. Tabs win
/// when most indented lines start with one; otherwise the most common leading
/// space width from 2 to 8 is used.
fn detect_tab_size(text: &str) -> TabSize {
    let mut tab_lines = 0usize;
    let mut space_lines = 0usize;
    let mut widths: HashMap<usize, usize> = HashMap::new();
    for line in text.lines().take(2_000) {
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            tab_lines += 1;
        } else if line.starts_with(' ') {
            space_lines += 1;
            let width = line.chars().take_while(|ch| *ch == ' ').count();
            if (2..=8).contains(&width) {
                *widths.entry(width).or_default() += 1;
            }
        }
    }
    if tab_lines > space_lines {
        TabSize {
            tab_size: 4,
            hard_tabs: true,
        }
    } else {
        TabSize {
            tab_size: widths
                .into_iter()
                .max_by_key(|(_, count)| *count)
                .map(|(width, _)| width)
                .unwrap_or(4),
            hard_tabs: false,
        }
    }
}

fn word_at(text: &str, cursor: usize) -> Option<std::ops::Range<usize>> {
    let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';
    let cursor = cursor.min(text.len());
    let mut start = cursor;
    while start > 0 {
        let ch = text[..start].chars().next_back()?;
        if !is_word(ch) {
            break;
        }
        start -= ch.len_utf8();
    }
    let mut end = cursor;
    while end < text.len() {
        let ch = text[end..].chars().next()?;
        if !is_word(ch) {
            break;
        }
        end += ch.len_utf8();
    }
    (start < end).then_some(start..end)
}

/// Rounds a byte offset down to the nearest UTF-8 character boundary.
fn char_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn line_start(text: &str, offset: usize) -> usize {
    let offset = char_boundary(text, offset);
    text[..offset].rfind('\n').map_or(0, |index| index + 1)
}

/// The line containing `offset`, including its trailing newline when present.
fn line_range_at(text: &str, offset: usize) -> std::ops::Range<usize> {
    let offset = char_boundary(text, offset);
    let start = line_start(text, offset);
    let end = text[offset..]
        .find('\n')
        .map_or(text.len(), |index| offset + index + 1);
    start..end
}

/// Every whole line a range touches. A range ending at a line start does not
/// include that line.
fn whole_lines(text: &str, range: &std::ops::Range<usize>) -> std::ops::Range<usize> {
    let start = line_start(text, range.start);
    let last = if range.end > range.start {
        range.end.saturating_sub(1).min(text.len())
    } else {
        range.start.min(text.len())
    };
    start..line_range_at(text, last).end
}

fn text_hash(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Applies a line command to every selection and returns the new document plus
/// the mapped selections. Edits with identical or overlapping original ranges
/// are collapsed so each line is changed once.
fn batch_line_edit(
    text: &str,
    selections: &[std::ops::Range<usize>],
    command: &impl Fn(&str, std::ops::Range<usize>) -> Option<lines::LineEdit>,
) -> Option<(String, Vec<std::ops::Range<usize>>)> {
    let mut edits = Vec::new();
    let mut seen = Vec::new();
    for selection in selections {
        if selection.start > selection.end || selection.end > text.len() || seen.contains(selection)
        {
            continue;
        }
        seen.push(selection.clone());
        let Some(edit) = command(text, selection.clone()) else {
            continue;
        };
        if edit.range.start > edit.range.end
            || edit.range.end > text.len()
            || edits
                .iter()
                .any(|existing: &lines::LineEdit| existing.range == edit.range)
        {
            continue;
        }
        edits.push(edit);
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|edit| edit.range.start);
    let mut out = String::with_capacity(text.len());
    let mut selections = Vec::with_capacity(edits.len());
    let mut last = 0usize;
    let mut delta: isize = 0;
    for edit in edits {
        if edit.range.start < last {
            continue;
        }
        out.push_str(&text[last..edit.range.start]);
        out.push_str(&edit.text);
        let start = edit
            .selection
            .start
            .saturating_add_signed(delta)
            .min(out.len());
        let end = edit
            .selection
            .end
            .saturating_add_signed(delta)
            .min(out.len());
        selections.push(start..end.max(start));
        delta += edit.text.len() as isize - edit.range.len() as isize;
        last = edit.range.end;
    }
    out.push_str(&text[last..]);
    // Mapped endpoints can land inside a multibyte character after edits.
    let boundary = |offset: usize| {
        let mut offset = offset.min(out.len());
        while offset > 0 && !out.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    };
    let selections = selections
        .into_iter()
        .map(|range| boundary(range.start)..boundary(range.end))
        .collect();
    Some((out, selections))
}

/// Selects the lines a caret or selection touches. Repeating it on a whole-line
/// selection adds the next line below.
fn select_line_range(text: &str, range: &std::ops::Range<usize>) -> std::ops::Range<usize> {
    if range.is_empty() {
        return line_range_at(text, range.start);
    }
    let whole = whole_lines(text, range);
    if whole == *range {
        let end = text[whole.end..]
            .find('\n')
            .map_or(text.len(), |index| whole.end + index + 1);
        whole.start..end
    } else {
        whole
    }
}

/// Matched bracket pairs, ignoring brackets inside quotes.
fn bracket_pairs(text: &str) -> Vec<(usize, usize)> {
    let mut stack: Vec<(char, usize)> = Vec::new();
    let mut pairs = Vec::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        match ch {
            // A contraction inside a comment is not an opening quote.
            '\'' if text[..index]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
                && text[index + 1..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphanumeric) => {}
            '\'' | '"' | '`' => quote = Some(ch),
            '(' | '[' | '{' => stack.push((ch, index)),
            ')' | ']' | '}' => {
                let expected = match ch {
                    ')' => '(',
                    ']' => '[',
                    '}' => '{',
                    _ => unreachable!(),
                };
                if let Some(position) = stack.iter().rposition(|(open, _)| *open == expected) {
                    let (_, start) = stack.remove(position);
                    pairs.push((start, index));
                }
            }
            _ => {}
        }
    }
    pairs
}

/// The matching bracket for a bracket at or immediately before `cursor`.
fn matching_bracket(text: &str, cursor: usize) -> Option<usize> {
    let pairs = bracket_pairs(text);
    let find = |offset: usize| {
        pairs.iter().find_map(|(start, end)| {
            if *start == offset {
                Some(*end)
            } else if *end == offset {
                Some(*start)
            } else {
                None
            }
        })
    };
    if cursor < text.len()
        && let Some(found) = find(cursor)
    {
        return Some(found);
    }
    if cursor > 0 {
        let previous = text[..cursor].char_indices().next_back()?.0;
        return find(previous);
    }
    None
}

fn enclosing_pair(text: &str, range: &std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
    bracket_pairs(text)
        .into_iter()
        .filter(|(start, end)| {
            *start <= range.start
                && range.end <= end + 1
                && (*start < range.start || range.end < end + 1)
        })
        .min_by_key(|(start, end)| end - start)
        .map(|(start, end)| start..end + 1)
}

/// Expands from nothing to a word or line, then outward through enclosing
/// bracket pairs, whole lines, and finally the document.
fn expand_range(
    text: &str,
    selection: &std::ops::Range<usize>,
    cursor: usize,
) -> Option<std::ops::Range<usize>> {
    if selection.is_empty() {
        if let Some(word) = word_at(text, cursor) {
            return Some(word);
        }
        let line = line_range_at(text, cursor);
        return (line.start < line.end).then_some(line);
    }
    if let Some(pair) = enclosing_pair(text, selection) {
        return Some(pair);
    }
    let lines = whole_lines(text, selection);
    if lines != *selection {
        return Some(lines);
    }
    (selection.start > 0 || selection.end < text.len()).then_some(0..text.len())
}

/// A best-effort step back when the expansion stack has been invalidated.
fn shrink_range(text: &str, selection: &std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
    if selection.is_empty() {
        return None;
    }
    if let Some((start, end)) = bracket_pairs(text)
        .into_iter()
        .find(|(start, end)| *start == selection.start && end + 1 == selection.end)
        && start + 1 < end
    {
        return Some(start + 1..end);
    }
    if let Some(word) = word_at(text, selection.start)
        && word.start >= selection.start
        && word.end <= selection.end
        && word != *selection
    {
        return Some(word);
    }
    let line = line_range_at(text, selection.start);
    (line.start >= selection.start && line.end <= selection.end && line != *selection)
        .then_some(line)
}

/// The byte offset for a zero-based line and character column, clamping to the
/// line's length and returning `None` when the line does not exist.
fn line_column_offset(text: &str, line: usize, column: usize) -> Option<usize> {
    let mut start = 0;
    for _ in 0..line {
        let index = text[start..].find('\n')?;
        start += index + 1;
    }
    let end = text[start..]
        .find('\n')
        .map_or(text.len(), |index| start + index);
    let line_text = &text[start..end];
    let byte = line_text
        .char_indices()
        .nth(column)
        .map(|(index, _)| index)
        .unwrap_or(line_text.len());
    Some(start + byte)
}

struct DocumentTab {
    document: TextDocument,
    buffer: Entity<EditorState>,
    saved: Rope,
    saved_crlf: bool,
    committed_dirty: bool,
    error: Option<String>,
    tab_size: TabSize,
    _edits: Subscription,
    _caret: Subscription,
}

struct SelectNextState {
    word: String,
    next: usize,
}

/// The last line where Ctrl+Alt+Up/Down placed a cursor.
struct VerticalCursorState {
    line: usize,
    column: usize,
}

/// Restores the original cursor set after undoing a multi-cursor line command.
struct UndoRestore {
    before_hash: u64,
    after_hash: u64,
    selections: Vec<std::ops::Range<usize>>,
    active: std::ops::Range<usize>,
}

impl DocumentTab {
    fn dirty(&self, cx: &App) -> bool {
        self.committed_dirty || self.buffer.read(cx).text() != &self.saved
    }

    fn composing(&self, window: &mut Window, cx: &mut App) -> bool {
        self.buffer.update(cx, |state, cx| {
            state.marked_text_range(window, cx).is_some()
        })
    }
}

pub struct Editor {
    project: Project,
    tabs: Vec<DocumentTab>,
    tab_titles: OnceCell<Vec<String>>,
    active: usize,
    tab_scroll: ScrollHandle,
    confirming: Option<EntityId>,
    cancel_focus: FocusHandle,
    /// Edit Mode is off: the buffer and line commands refuse changes.
    pub read_only: bool,
    options: ViewOptions,
    line_prompt: Option<LinePrompt>,
    pub search: Option<SearchBar>,
    search_history: Vec<String>,
    select_next: Option<SelectNextState>,
    vertical_cursor: Option<VerticalCursorState>,
    selection_stack: Vec<std::ops::Range<usize>>,
    selection_expanded: Option<std::ops::Range<usize>>,
    /// Selections created by VICE's own multi-cursor commands, so line
    /// commands can act on all of them despite gpui-base exposing only the
    /// active range.
    tracked_selections: Vec<std::ops::Range<usize>>,
    tracked_active: Option<std::ops::Range<usize>>,
    tracked_text_hash: u64,
    undo_restore: Option<UndoRestore>,
}

impl EventEmitter<DocumentSaved> for Editor {}
impl EventEmitter<ViewOptionsChanged> for Editor {}

impl Editor {
    pub fn new(project: Project, options: ViewOptions, cx: &mut Context<Self>) -> Self {
        Self {
            project,
            tabs: Vec::new(),
            tab_titles: OnceCell::new(),
            active: 0,
            tab_scroll: ScrollHandle::new(),
            confirming: None,
            cancel_focus: cx.focus_handle().tab_stop(true),
            read_only: false,
            options,
            line_prompt: None,
            search: None,
            search_history: Vec::new(),
            select_next: None,
            vertical_cursor: None,
            selection_stack: Vec::new(),
            selection_expanded: None,
            tracked_selections: Vec::new(),
            tracked_active: None,
            tracked_text_hash: 0,
            undo_restore: None,
        }
    }

    /// Turns the read-only state on or off with Edit Mode.
    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        if self.read_only != read_only {
            self.read_only = read_only;
            cx.notify();
        }
    }

    /// Applies display options chosen in Settings to every open tab.
    pub fn apply_options(
        &mut self,
        options: ViewOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_options(options, window, cx);
    }

    fn set_options(&mut self, options: ViewOptions, window: &mut Window, cx: &mut Context<Self>) {
        self.options = options;
        for tab in &self.tabs {
            tab.buffer.update(cx, |state, cx| {
                state.set_soft_wrap(options.soft_wrap, window, cx);
                state.set_show_whitespaces(options.whitespace, window, cx);
            });
        }
        cx.emit(ViewOptionsChanged(options));
        cx.notify();
    }

    /// Whether the active tab accepts a line command now.
    fn editable_tab(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EditorState>> {
        if self.confirming.is_some() {
            return None;
        }
        let tab = self.tabs.get(self.active)?;
        (!tab.composing(window, cx)).then(|| tab.buffer.clone())
    }

    /// Runs a line command on the active tab as one undoable edit.
    fn line_command(
        &mut self,
        command: impl Fn(&str, std::ops::Range<usize>) -> Option<lines::LineEdit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let Some(buffer) = self.editable_tab(window, cx) else {
            return;
        };
        let (text, active) = {
            let state = buffer.read(cx);
            (state.text().to_string(), state.selected_range())
        };
        let hash = text_hash(&text);
        let selections = if !self.tracked_selections.is_empty()
            && self.tracked_text_hash == hash
            && self.tracked_active.as_ref() == Some(&active)
        {
            self.tracked_selections.clone()
        } else {
            vec![active.clone()]
        };
        let Some((new_text, new_selections)) = batch_line_edit(&text, &selections, &command) else {
            return;
        };
        let new_hash = text_hash(&new_text);
        self.undo_restore = Some(UndoRestore {
            before_hash: hash,
            after_hash: new_hash,
            selections: selections.clone(),
            active: active.clone(),
        });
        let selections_for_update = new_selections.clone();
        let active_after = buffer.update(cx, move |state, cx| {
            let len = state.text().len();
            state.set_selected_range(0..len, cx);
            state.replace(new_text, window, cx);
            if let Some(first) = selections_for_update.first() {
                state.set_selected_range(first.clone(), cx);
                for range in &selections_for_update[1..] {
                    state.add_selection(range.clone(), cx);
                }
            }
            state.focus(window, cx);
            state.selected_range()
        });
        self.tracked_selections = new_selections;
        self.tracked_active = Some(active_after);
        self.tracked_text_hash = new_hash;
    }

    fn toggle_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(style) = self
            .tabs
            .get(self.active)
            .and_then(|tab| lines::comment_style(&tab.document.relative))
        else {
            return;
        };
        self.line_command(
            |text, selection| lines::toggle_comment(text, selection, style),
            window,
            cx,
        );
    }

    fn open_line_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirming.is_some() || self.tabs.is_empty() {
            return;
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("editor.goto_placeholder")));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.go_to_line(window, cx);
            }
        });
        window.focus(&input.focus_handle(cx), cx);
        self.line_prompt = Some(LinePrompt {
            input,
            error: None,
            _events: events,
        });
        cx.notify();
    }

    fn close_line_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.line_prompt = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Opens the find bar, or the find-and-replace form. The active document's
    /// built-in matcher highlights the matches; this bar owns only the controls.
    pub fn open_search(&mut self, replace_mode: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirming.is_some() || self.tabs.is_empty() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let replaceable = tab.buffer.read(cx).is_replaceable();
        let replace_mode = replace_mode && replaceable;
        let selected = tab.buffer.read(cx).selected_text().to_string();
        let had_bar = self.search.is_some();

        if self.search.is_none() {
            let query =
                cx.new(|cx| InputState::new(window, cx).placeholder(t("editor.find_placeholder")));
            if !selected.is_empty() && !selected.contains('\n') {
                query.update(cx, |input, cx| input.set_value(selected, window, cx));
            }
            let replace = cx
                .new(|cx| InputState::new(window, cx).placeholder(t("editor.replace_placeholder")));
            let query_events =
                cx.subscribe_in(&query, window, |this, _, event, window, cx| match event {
                    InputEvent::Change => {
                        if let Some(search) = &mut this.search {
                            search.history_index = None;
                        }
                        this.apply_search(true, cx)
                    }
                    InputEvent::PressEnter { shift, .. } => {
                        this.remember_search(cx);
                        this.step_search(!shift, window, cx)
                    }
                    _ => {}
                });
            let replace_events =
                cx.subscribe_in(&replace, window, |this, _, event, window, cx| match event {
                    InputEvent::PressEnter {
                        secondary: true, ..
                    } => {
                        this.remember_search(cx);
                        this.replace_all(window, cx)
                    }
                    InputEvent::PressEnter { .. } => {
                        this.remember_search(cx);
                        this.replace_current(window, cx)
                    }
                    _ => {}
                });
            self.search = Some(SearchBar {
                query,
                replace,
                replace_mode,
                case_insensitive: true,
                mode: SearchMode::Literal,
                matches: Vec::new(),
                current: None,
                scope: None,
                decorations: None,
                regex: None,
                error: None,
                history_index: None,
                history_draft: String::new(),
                _query_events: query_events,
                _replace_events: replace_events,
            });
        } else if let Some(search) = &mut self.search {
            search.replace_mode = replace_mode;
        }

        self.apply_search(true, cx);
        if let Some(search) = &self.search {
            let focus_replace =
                replace_mode && had_bar && !search.query.read(cx).value().trim().is_empty();
            if focus_replace {
                window.focus(&search.replace.focus_handle(cx), cx);
            } else {
                window.focus(&search.query.focus_handle(cx), cx);
                search
                    .query
                    .update(cx, |input, cx| input.select_all(window, cx));
            }
        }
        cx.notify();
    }

    fn apply_search(&mut self, reveal: bool, cx: &mut Context<Self>) {
        let Some((query, case_insensitive, mode, existing, scope, current)) =
            self.search.as_ref().map(|search| {
                (
                    search.query.read(cx).value().to_string(),
                    search.case_insensitive,
                    search.mode,
                    search.decorations.clone(),
                    search.scope.clone(),
                    search.current,
                )
            })
        else {
            return;
        };
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let text = tab.buffer.read(cx).text().to_string();
        let (regex, matches, error) = match search_pattern(mode, &query, case_insensitive) {
            Ok(Some(regex)) => {
                let mut matches = ranges_from_regex(&regex, &text);
                if let Some(scope) = &scope {
                    matches.retain(|range| range.start >= scope.start && range.end <= scope.end);
                }
                (Some(regex), matches, None)
            }
            Ok(None) => (None, Vec::new(), None),
            Err(reason) => (
                None,
                Vec::new(),
                Some(tf("editor.regex_invalid", &[("reason", &reason)])),
            ),
        };
        let collection = existing.unwrap_or_else(|| {
            tab.buffer.update(cx, |state, cx| {
                state.create_range_decorations_collection(Vec::new(), cx)
            })
        });
        let decorations = matches
            .iter()
            .map(|range| {
                RangeDecoration::new(range.clone())
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(cx.theme().yellow.opacity(0.35))
            })
            .collect();
        collection.set(decorations, cx);
        let next_current = if matches.is_empty() {
            None
        } else if reveal {
            Some(0)
        } else {
            Some(current.unwrap_or(0).min(matches.len() - 1))
        };
        if reveal && let Some(range) = matches.first() {
            let range = range.clone();
            tab.buffer
                .update(cx, |state, cx| state.set_selected_range(range, cx));
        }
        if let Some(search) = &mut self.search {
            search.matches = matches;
            search.current = next_current;
            search.decorations = Some(collection);
            search.regex = if mode == SearchMode::Regex {
                regex
            } else {
                None
            };
            search.error = error;
        }
        cx.notify();
    }

    fn step_search(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_search(cx);
        let Some((matches, current)) = self
            .search
            .as_ref()
            .map(|search| (search.matches.clone(), search.current))
        else {
            return;
        };
        let len = matches.len();
        if len == 0 {
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let selection = tab.buffer.read(cx).selected_range();
        let current = current.filter(|index| matches.get(*index) == Some(&selection));
        let next = match current {
            Some(index) if forward => (index + 1) % len,
            Some(index) => (index + len - 1) % len,
            None if forward => matches
                .iter()
                .position(|range| range.start >= selection.end)
                .unwrap_or(0),
            None => matches
                .iter()
                .rposition(|range| range.end <= selection.start)
                .unwrap_or(len - 1),
        };
        let range = matches[next].clone();
        let unfolded = range.clone();
        tab.buffer.update(cx, |state, cx| {
            state.set_selected_range(range, cx);
            let line = state.cursor_position().line as usize;
            if let Some(candidate) = state
                .fold_candidates()
                .iter()
                .filter(|candidate| candidate.start_line <= line && line <= candidate.end_line)
                .min_by_key(|candidate| candidate.end_line - candidate.start_line)
                .map(|candidate| (candidate.start_line, candidate.end_line))
                && candidate.0 + 1 < candidate.1
            {
                state.unfold_at(lsp_types::Position::new(candidate.0 as u32 + 1, 0), cx);
                state.set_selected_range(unfolded.clone(), cx);
            }
        });
        if let Some(search) = &mut self.search {
            search.current = Some(next);
        }
        if let Some(search) = &self.search {
            window.focus(&search.query.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_search(cx);
        let Some((replace_mode, replacement, current, matches, regex)) =
            self.search.as_ref().map(|search| {
                (
                    search.replace_mode,
                    search.replace.read(cx).value().to_string(),
                    search.current,
                    search.matches.clone(),
                    search.regex.clone(),
                )
            })
        else {
            return;
        };
        if !replace_mode {
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let index = current.unwrap_or(0);
        let Some(range) = matches.get(index).cloned() else {
            return;
        };
        let text = tab.buffer.read(cx).text().to_string();
        let expanded = expand_replacement(regex.as_ref(), &text, &range, &replacement);
        let resume = range.start + expanded.len();
        tab.buffer.update(cx, |state, cx| {
            state.set_selected_range(range, cx);
            state.replace(expanded, window, cx);
        });
        self.apply_search(false, cx);
        if let Some(search) = &mut self.search {
            // Continue after the inserted text, so a replacement that still
            // matches the query cannot grow in place forever.
            search.current = search
                .matches
                .iter()
                .position(|candidate| candidate.start >= resume);
        }
        if let Some(search) = &self.search {
            window.focus(&search.replace.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_search(cx);
        let Some((replace_mode, replacement, query, case_insensitive, mode, scope)) =
            self.search.as_ref().map(|search| {
                (
                    search.replace_mode,
                    search.replace.read(cx).value().to_string(),
                    search.query.read(cx).value().to_string(),
                    search.case_insensitive,
                    search.mode,
                    search.scope.clone(),
                )
            })
        else {
            return;
        };
        if !replace_mode {
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let Ok(Some(regex)) = search_pattern(mode, &query, case_insensitive) else {
            return;
        };
        // The visible match list is capped for rendering; Replace All must
        // still cover every occurrence in the document.
        let mut matches =
            ranges_from_regex_with_limit(&regex, &tab.buffer.read(cx).text().to_string(), None);
        if let Some(scope) = &scope {
            matches.retain(|range| range.start >= scope.start && range.end <= scope.end);
        }
        if matches.is_empty() {
            return;
        }
        let text = tab.buffer.read(cx).text().to_string();
        let mut replaced = String::with_capacity(text.len());
        let mut last = 0;
        for range in &matches {
            replaced.push_str(&text[last..range.start]);
            replaced.push_str(&expand_replacement(
                Some(&regex),
                &text,
                range,
                &replacement,
            ));
            last = range.end;
        }
        replaced.push_str(&text[last..]);
        tab.buffer.update(cx, |state, cx| {
            state.set_selected_range(0..text.len(), cx);
            state.replace(replaced, window, cx);
        });
        self.apply_search(false, cx);
        if let Some(search) = &self.search {
            window.focus(&search.replace.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn toggle_case(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search {
            search.case_insensitive = !search.case_insensitive;
        }
        self.apply_search(true, cx);
        if let Some(search) = &self.search {
            window.focus(&search.query.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn set_search_mode(&mut self, mode: SearchMode, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search {
            search.mode = if search.mode == mode {
                SearchMode::Literal
            } else {
                mode
            };
        }
        self.apply_search(true, cx);
        if let Some(search) = &self.search {
            window.focus(&search.query.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn remember_search(&mut self, cx: &App) {
        let Some(search) = &self.search else {
            return;
        };
        let query = search.query.read(cx).value().trim().to_string();
        if query.is_empty() {
            return;
        }
        self.search_history.retain(|entry| entry != &query);
        self.search_history.insert(0, query);
        self.search_history.truncate(50);
    }

    fn recall_search_history(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = &self.search else {
            return;
        };
        let len = self.search_history.len();
        if len == 0 {
            return;
        }
        let current_index = search.history_index;
        let draft = if current_index.is_none() {
            search.query.read(cx).value().to_string()
        } else {
            search.history_draft.clone()
        };
        let next = if back {
            match current_index {
                None => Some(0),
                Some(index) if index + 1 < len => Some(index + 1),
                Some(_) => Some(len - 1),
            }
        } else {
            match current_index {
                None => return,
                Some(0) => None,
                Some(index) => Some(index - 1),
            }
        };
        let value = match next {
            Some(index) => self.search_history[index].clone(),
            None => draft.clone(),
        };
        let Some(search) = self.search.as_mut() else {
            return;
        };
        search.history_index = next;
        search.history_draft = draft;
        search.query.update(cx, |input, cx| {
            input.set_value(value, window, cx);
            input.select_all(window, cx);
        });
        self.apply_search(true, cx);
        cx.notify();
    }

    fn toggle_search_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.search.as_ref().and_then(|search| search.scope.clone());
        let scope = if current.is_some() {
            None
        } else {
            match self.tabs.get(self.active) {
                Some(tab) => current_selection_range(tab.buffer.read(cx)),
                None => None,
            }
        };
        if current.is_none() && scope.is_none() {
            return;
        }
        if let Some(search) = &mut self.search {
            search.scope = scope;
        }
        self.apply_search(true, cx);
        if let Some(search) = &self.search {
            window.focus(&search.query.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn select_all_matches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_search(cx);
        let Some(matches) = self.search.as_ref().map(|search| search.matches.clone()) else {
            return;
        };
        if matches.is_empty() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let active = tab.buffer.update(cx, |state, cx| {
            state.set_selected_range(matches[0].clone(), cx);
            for range in &matches[1..] {
                state.add_selection(range.clone(), cx);
            }
            state.selected_range()
        });
        self.tracked_active = Some(active);
        self.tracked_text_hash = text_hash(&tab.buffer.read(cx).text().to_string());
        self.tracked_selections = matches;
        window.focus(&tab.buffer.focus_handle(cx), cx);
        cx.notify();
    }

    /// Zed-style Ctrl+D: select the word at the caret, then add the next
    /// occurrence of the same word on each further press.
    fn select_next_occurrence(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let (text, cursor, selection) = {
            let state = tab.buffer.read(cx);
            (
                state.text().to_string(),
                state.cursor(),
                current_selection_range(state),
            )
        };
        let (word, seed) = match &selection {
            Some(range) => {
                let Some(word) = text.get(range.clone()) else {
                    return;
                };
                if word.is_empty() || word.contains('\n') {
                    return;
                }
                (word.to_string(), range.clone())
            }
            None => {
                let Some(range) = word_at(&text, cursor) else {
                    return;
                };
                (text[range.clone()].to_string(), range)
            }
        };
        let Ok(regex) = RegexBuilder::new(&regex::escape(&word)).build() else {
            return;
        };
        let occurrences = ranges_from_regex(&regex, &text);
        if occurrences.len() <= 1 {
            tab.buffer
                .update(cx, |state, cx| state.set_selected_range(seed.clone(), cx));
            window.focus(&tab.buffer.focus_handle(cx), cx);
            cx.notify();
            return;
        }
        let seed_index = occurrences
            .iter()
            .position(|range| range == &seed || (range.start <= cursor && cursor < range.end))
            .unwrap_or(0);
        if selection.is_none() {
            let seed_for_track = seed.clone();
            let active = tab.buffer.update(cx, |state, cx| {
                state.set_selected_range(seed, cx);
                state.selected_range()
            });
            self.tracked_selections = vec![seed_for_track];
            self.tracked_active = Some(active);
            self.tracked_text_hash = text_hash(&text);
            self.select_next = Some(SelectNextState {
                word,
                next: seed_index + 1,
            });
        } else {
            let next = if self
                .select_next
                .as_ref()
                .is_some_and(|state| state.word == word)
            {
                self.select_next
                    .as_ref()
                    .map(|state| state.next)
                    .unwrap_or(0)
            } else {
                seed_index + 1
            };
            let occurrence = occurrences[next % occurrences.len()].clone();
            let occurrence_for_track = occurrence.clone();
            let hash = text_hash(&text);
            if self.tracked_text_hash != hash || self.tracked_selections.is_empty() {
                self.tracked_selections = vec![seed];
            }
            let active = tab.buffer.update(cx, |state, cx| {
                state.add_selection(occurrence, cx);
                state.selected_range()
            });
            if !self.tracked_selections.contains(&occurrence_for_track) {
                self.tracked_selections.push(occurrence_for_track);
            }
            self.tracked_active = Some(active);
            self.tracked_text_hash = hash;
            self.select_next = Some(SelectNextState {
                word,
                next: next + 1,
            });
        }
        window.focus(&tab.buffer.focus_handle(cx), cx);
        cx.notify();
    }

    /// Adds one cursor on the line above or below the previous one, keeping the
    /// starting column. Editing or switching tabs resets the stack.
    fn add_vertical_cursor(&mut self, above: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.tabs.get(self.active).map(|tab| tab.buffer.clone()) else {
            return;
        };
        // The binding lives in the shared Input context so it wins over the
        // engine's own vertical-cursor action; only act when the text surface
        // itself has focus, not the find bar.
        if !buffer.read(cx).has_selection_focus(window, cx) {
            return;
        }
        let (text, cursor) = {
            let state = buffer.read(cx);
            (state.text().to_string(), state.cursor())
        };
        let current_line = text[..cursor].matches('\n').count();
        let line_start = text[..cursor].rfind('\n').map_or(0, |index| index + 1);
        let current_column = text[line_start..cursor].chars().count();
        let (line, column) = match &self.vertical_cursor {
            Some(previous) => {
                let Some(line) = (if above {
                    previous.line.checked_sub(1)
                } else {
                    Some(previous.line + 1)
                }) else {
                    return;
                };
                (line, previous.column)
            }
            None => {
                let Some(line) = (if above {
                    current_line.checked_sub(1)
                } else {
                    Some(current_line + 1)
                }) else {
                    return;
                };
                (line, current_column)
            }
        };
        let Some(offset) = line_column_offset(&text, line, column) else {
            return;
        };
        let starting = self.vertical_cursor.is_none();
        let hash = text_hash(&text);
        let initial_active = buffer.read(cx).selected_range();
        let active = buffer.update(cx, |state, cx| {
            state.add_selection(offset..offset, cx);
            state.selected_range()
        });
        if starting || self.tracked_text_hash != hash || self.tracked_selections.is_empty() {
            self.tracked_selections = vec![initial_active];
        }
        let cursor = offset..offset;
        if !self.tracked_selections.contains(&cursor) {
            self.tracked_selections.push(cursor);
        }
        self.tracked_active = Some(active);
        self.tracked_text_hash = hash;
        self.vertical_cursor = Some(VerticalCursorState { line, column });
        window.focus(&buffer.focus_handle(cx), cx);
        cx.notify();
    }

    fn select_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.tabs.get(self.active).map(|tab| tab.buffer.clone()) else {
            return;
        };
        let (text, selected) = {
            let state = buffer.read(cx);
            (state.text().to_string(), state.selected_range())
        };
        let range = select_line_range(&text, &selected);
        buffer.update(cx, |state, cx| state.set_selected_range(range, cx));
        self.selection_stack.clear();
        self.selection_expanded = None;
        window.focus(&buffer.focus_handle(cx), cx);
        cx.notify();
    }

    fn join_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.line_command(lines::join, window, cx);
    }

    fn goto_enclosing_bracket(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.tabs.get(self.active).map(|tab| tab.buffer.clone()) else {
            return;
        };
        let (text, selected) = {
            let state = buffer.read(cx);
            (state.text().to_string(), state.selected_range())
        };
        let pair = bracket_pairs(&text)
            .into_iter()
            .filter(|(start, end)| *start < selected.start && selected.end < end + 1)
            .min_by_key(|(start, end)| end - start);
        let Some((start, _)) = pair else {
            return;
        };
        buffer.update(cx, |state, cx| state.set_selected_range(start..start, cx));
        window.focus(&buffer.focus_handle(cx), cx);
        cx.notify();
    }

    fn toggle_fold(&mut self, cx: &mut Context<Self>) {
        let Some(buffer) = self.tabs.get(self.active).map(|tab| tab.buffer.clone()) else {
            return;
        };
        buffer.update(cx, |state, cx| {
            let line = state.cursor_position().line as usize;
            let candidate = state
                .fold_candidates()
                .iter()
                .filter(|candidate| candidate.start_line <= line && line <= candidate.end_line)
                .min_by_key(|candidate| candidate.end_line - candidate.start_line)
                .map(|candidate| (candidate.start_line, candidate.end_line));
            let Some((start, end)) = candidate else {
                return;
            };
            let probe = start + 1;
            if probe < end && state.unfold_at(lsp_types::Position::new(probe as u32, 0), cx) {
                return;
            }
            state.set_folded(start, true, cx);
        });
        cx.notify();
    }

    fn goto_matching_bracket(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.tabs.get(self.active).map(|tab| tab.buffer.clone()) else {
            return;
        };
        let (text, cursor) = {
            let state = buffer.read(cx);
            (state.text().to_string(), state.cursor())
        };
        let Some(target) = matching_bracket(&text, cursor) else {
            return;
        };
        buffer.update(cx, |state, cx| state.set_selected_range(target..target, cx));
        window.focus(&buffer.focus_handle(cx), cx);
        cx.notify();
    }

    fn expand_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.tabs.get(self.active).map(|tab| tab.buffer.clone()) else {
            return;
        };
        let (text, selected) = {
            let state = buffer.read(cx);
            (state.text().to_string(), state.selected_range())
        };
        let Some(next) = expand_range(&text, &selected, selected.start) else {
            return;
        };
        self.selection_stack.push(selected);
        self.selection_expanded = Some(next.clone());
        buffer.update(cx, |state, cx| state.set_selected_range(next, cx));
        window.focus(&buffer.focus_handle(cx), cx);
        cx.notify();
    }

    fn shrink_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.tabs.get(self.active).map(|tab| tab.buffer.clone()) else {
            return;
        };
        let (text, selected) = {
            let state = buffer.read(cx);
            (state.text().to_string(), state.selected_range())
        };
        let previous = if self.selection_expanded.as_ref() == Some(&selected) {
            self.selection_stack.pop()
        } else {
            None
        };
        let Some(target) = previous.or_else(|| shrink_range(&text, &selected)) else {
            return;
        };
        self.selection_expanded = Some(target.clone());
        buffer.update(cx, |state, cx| state.set_selected_range(target, cx));
        window.focus(&buffer.focus_handle(cx), cx);
        cx.notify();
    }

    fn find_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            self.open_search(false, window, cx);
            if let Some(query) = self.search_history.first().cloned() {
                if let Some(search) = &self.search {
                    search
                        .query
                        .update(cx, |state, cx| state.set_value(query, window, cx));
                }
                self.apply_search(false, cx);
                // Treat the prefilled query as a fresh search so the first F3
                // lands on the first (or last) match rather than advancing.
                if let Some(search) = &mut self.search {
                    search.current = None;
                }
            }
        } else {
            self.apply_search(false, cx);
        }
        self.step_search(forward, window, cx);
    }

    fn show_completions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        tab.buffer
            .update(cx, |state, cx| state.show_completions(window, cx));
        window.focus(&tab.buffer.focus_handle(cx), cx);
        cx.notify();
    }

    fn fold_all(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(self.active) {
            tab.buffer.update(cx, |state, cx| state.fold_all(cx));
        }
        cx.notify();
    }

    fn unfold_all(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(self.active) {
            tab.buffer.update(cx, |state, cx| state.unfold_all(cx));
        }
        cx.notify();
    }

    fn toggle_line_endings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read_only = self.read_only || self.confirming.is_some();
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if read_only {
            tab.error = Some(t("editor.locked_save"));
            cx.notify();
            return;
        }
        let crlf = !tab.document.crlf();
        tab.document.set_crlf(crlf);
        tab.committed_dirty = tab.buffer.read(cx).text() != &tab.saved || crlf != tab.saved_crlf;
        tab.error = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    fn toggle_replace_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let replaceable = self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.buffer.read(cx).is_replaceable());
        if !replaceable {
            return;
        }
        let mut replace_mode = false;
        if let Some(search) = &mut self.search {
            search.replace_mode = !search.replace_mode;
            replace_mode = search.replace_mode;
        }
        if let Some(tab) = self.tabs.get(self.active) {
            tab.buffer.update(cx, |state, cx| {
                state.set_search_replace_mode(replace_mode, cx)
            });
        }
        if let Some(search) = &self.search {
            let focus = if replace_mode {
                search.replace.focus_handle(cx)
            } else {
                search.query.focus_handle(cx)
            };
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_search(cx);
        if let Some(collection) = self
            .search
            .as_mut()
            .and_then(|search| search.decorations.take())
        {
            collection.dispose(cx);
        }
        self.search = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn search_matches(&self, _cx: &App) -> usize {
        self.search
            .as_ref()
            .map(|search| search.matches.len())
            .unwrap_or(0)
    }

    fn search_bar(&self, search: &SearchBar, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let query_empty = search.query.read(cx).value().trim().is_empty();
        let selection_available = search.scope.is_some()
            || self
                .tabs
                .get(self.active)
                .is_some_and(|tab| !tab.buffer.read(cx).selected_text().to_string().is_empty());
        let (has_matches, label, replaceable) = if let Some(tab) = self.tabs.get(self.active) {
            let count = search.matches.len();
            (
                count > 0,
                if query_empty || count == 0 {
                    String::new()
                } else {
                    format!("{}/{}", search.current.map_or(1, |index| index + 1), count)
                },
                tab.buffer.read(cx).is_replaceable(),
            )
        } else {
            (false, String::new(), false)
        };
        div()
            .id("editor-find-bar")
            .debug_selector(|| "editor-find-bar".into())
            .flex()
            .flex_col()
            .flex_none()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.background)
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.close_search(window, cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if (event.keystroke.key == "up" || event.keystroke.key == "down")
                    && this
                        .search
                        .as_ref()
                        .is_some_and(|search| search.query.focus_handle(cx).is_focused(window))
                {
                    this.recall_search_history(event.keystroke.key == "up", window, cx);
                    cx.stop_propagation();
                } else if event.keystroke.key == "enter" && event.keystroke.modifiers.alt {
                    this.select_all_matches(window, cx);
                    cx.stop_propagation();
                } else if event.keystroke.key == "l"
                    && event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.shift
                {
                    this.toggle_search_selection(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .py(px(6.))
                    .child(
                        Input::new(&search.query)
                            .id("editor-find-input")
                            .aria_label(t("editor.find"))
                            .small()
                            .w(px(220.)),
                    )
                    .child(
                        div()
                            .id("editor-search-count")
                            .debug_selector(|| "editor-search-count".into())
                            .flex_none()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .min_w(px(40.))
                            .child(label),
                    )
                    .when_some(search.error.as_ref(), |row, error| {
                        row.child(
                            div()
                                .id("editor-search-error")
                                .debug_selector(|| "editor-search-error".into())
                                .flex_none()
                                .text_sm()
                                .text_color(theme.danger)
                                .child(error.clone()),
                        )
                    })
                    .child(
                        Button::new("editor-find-prev")
                            .compact()
                            .ghost()
                            .icon(Icon::new(IconName::ChevronUp))
                            .tooltip(t("editor.find_prev"))
                            .disabled(!has_matches)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.step_search(false, window, cx)
                            })),
                    )
                    .child(
                        Button::new("editor-find-next")
                            .compact()
                            .ghost()
                            .icon(Icon::new(IconName::ChevronDown))
                            .tooltip(t("editor.find_next"))
                            .disabled(!has_matches)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.step_search(true, window, cx)
                            })),
                    )
                    .child(
                        Button::new("editor-find-case")
                            .compact()
                            .ghost()
                            .icon(Icon::new(IconName::CaseSensitive))
                            .tooltip(t("editor.match_case"))
                            .selected(!search.case_insensitive)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_case(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("editor-find-word")
                            .compact()
                            .ghost()
                            .icon(Icon::new(IconName::WholeWord))
                            .tooltip(t("editor.whole_word"))
                            .selected(search.mode == SearchMode::WholeWord)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_search_mode(SearchMode::WholeWord, window, cx)
                            })),
                    )
                    .child(
                        Button::new("editor-find-regex")
                            .compact()
                            .ghost()
                            .icon(Icon::new(IconName::Regex))
                            .tooltip(t("editor.regex"))
                            .selected(search.mode == SearchMode::Regex)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_search_mode(SearchMode::Regex, window, cx)
                            })),
                    )
                    .child(
                        Button::new("editor-find-selection")
                            .compact()
                            .ghost()
                            .icon(Icon::new(IconName::SquareDashed))
                            .tooltip(t("editor.find_in_selection"))
                            .selected(search.scope.is_some())
                            .disabled(!selection_available)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_search_selection(window, cx)
                            })),
                    )
                    .child(
                        Button::new("editor-select-all-matches")
                            .compact()
                            .ghost()
                            .icon(Icon::new(IconName::ListChecks))
                            .tooltip(t("editor.select_all_matches"))
                            .disabled(!has_matches)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_all_matches(window, cx)
                            })),
                    )
                    .when(replaceable, |row| {
                        row.child(
                            Button::new("editor-find-replace-toggle")
                                .compact()
                                .ghost()
                                .icon(Icon::new(IconName::Replace))
                                .tooltip(t("editor.replace"))
                                .selected(search.replace_mode)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_replace_mode(window, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("editor-find-close")
                            .compact()
                            .ghost()
                            .icon(Icon::new(IconName::Close))
                            .tooltip(t("editor.close_search"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_search(window, cx)),
                            ),
                    ),
            )
            .when(search.replace_mode && replaceable, |bar| {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .px(px(8.))
                        .pb(px(6.))
                        .child(
                            Input::new(&search.replace)
                                .id("editor-replace-input")
                                .aria_label(t("editor.replace"))
                                .small()
                                .w(px(220.)),
                        )
                        .child(
                            Button::new("editor-replace-one")
                                .compact()
                                .label(t("editor.replace"))
                                .disabled(!has_matches)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.replace_current(window, cx)
                                })),
                        )
                        .child(
                            Button::new("editor-replace-all")
                                .compact()
                                .label(t("editor.replace_all"))
                                .disabled(!has_matches)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.replace_all(window, cx)),
                                ),
                        ),
                )
            })
    }

    fn go_to_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = &mut self.line_prompt else {
            return;
        };
        let text = prompt.input.read(cx).value().to_string();
        let Some((line, column)) = lines::parse_line_target(&text) else {
            prompt.error = Some(t("editor.goto_invalid"));
            cx.notify();
            return;
        };
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        tab.buffer.update(cx, |state, cx| {
            let last = state.text().lines_len().saturating_sub(1);
            let line = (line - 1).min(last);
            if let Some(candidate) = state
                .fold_candidates()
                .iter()
                .filter(|candidate| candidate.start_line <= line && line <= candidate.end_line)
                .min_by_key(|candidate| candidate.end_line - candidate.start_line)
                .map(|candidate| (candidate.start_line, candidate.end_line))
                && candidate.0 + 1 < candidate.1
            {
                state.unfold_at(lsp_types::Position::new(candidate.0 as u32 + 1, 0), cx);
            }
            let position =
                lsp_types::Position::new(line as u32, (column - 1).min(u32::MAX as usize) as u32);
            state.set_cursor_position(position, window, cx);
        });
        self.line_prompt = None;
        cx.notify();
    }

    /// Moves the caret to a zero-based line and UTF-16 column in the active tab.
    pub fn jump_to(
        &mut self,
        line: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        tab.buffer.update(cx, |state, cx| {
            let last = state.text().lines_len().saturating_sub(1);
            let line = line.min(last);
            let text = state.text().to_string();
            let line_text = text.lines().nth(line).unwrap_or("");
            let mut utf16 = 0usize;
            let mut chars = 0u32;
            for character in line_text.chars() {
                if utf16 >= column {
                    break;
                }
                utf16 += character.len_utf16();
                chars += 1;
            }
            if let Some(candidate) = state
                .fold_candidates()
                .iter()
                .filter(|candidate| candidate.start_line <= line && line <= candidate.end_line)
                .min_by_key(|candidate| candidate.end_line - candidate.start_line)
                .map(|candidate| (candidate.start_line, candidate.end_line))
                && candidate.0 + 1 < candidate.1
            {
                state.unfold_at(lsp_types::Position::new(candidate.0 as u32 + 1, 0), cx);
            }
            state.set_cursor_position(lsp_types::Position::new(line as u32, chars), window, cx);
        });
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The active tab's caret position, for callers that jump between surfaces.
    #[cfg(test)]
    pub fn cursor_position(&self, cx: &App) -> Option<lsp_types::Position> {
        self.tabs
            .get(self.active)
            .map(|tab| tab.buffer.read(cx).cursor_position())
    }

    pub fn has_tabs(&self) -> bool {
        !self.tabs.is_empty()
    }

    /// The active tab's buffer text, for tests outside this module.
    #[cfg(test)]
    pub fn active_text(&self, cx: &App) -> Option<String> {
        self.tabs
            .get(self.active)
            .map(|tab| tab.buffer.read(cx).text().to_string())
    }

    /// Replaces the active tab's text, for tests outside this module.
    #[cfg(test)]
    pub fn set_active_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let len = tab.buffer.read(cx).text().len();
        tab.buffer.update(cx, |state, cx| {
            state.set_selected_range(0..len, cx);
            state.replace(text.to_owned(), window, cx);
        });
    }

    fn tab_titles(&self) -> &[String] {
        self.tab_titles.get_or_init(|| {
            let mut counts = HashMap::new();
            for tab in &self.tabs {
                for suffix in path_suffixes(&tab.document.relative) {
                    *counts.entry(suffix).or_insert(0usize) += 1;
                }
            }
            self.tabs
                .iter()
                .map(|tab| {
                    let path = tab.document.relative.as_path();
                    let filename = path.file_name().unwrap();
                    if counts[Path::new(filename)] == 1 {
                        return filename.to_string_lossy().into_owned();
                    }
                    let suffix = path_suffixes(path)
                        .take_while(|suffix| counts[suffix] == 1)
                        .last()
                        .unwrap_or(path);
                    let parent = suffix.parent().unwrap();
                    let folder = if parent.as_os_str().is_empty() {
                        Path::new(".")
                    } else {
                        parent
                    };
                    format!("{} · {}", filename.to_string_lossy(), folder.display())
                })
                .collect()
        })
    }

    pub fn is_dirty(&self, cx: &App) -> bool {
        self.tabs.iter().any(|tab| tab.dirty(cx))
    }

    pub fn focus_active(&self, window: &mut Window, cx: &mut App) {
        if self.confirming.is_some() {
            window.focus(&self.cancel_focus, cx);
        } else if let Some(tab) = self.tabs.get(self.active) {
            window.focus(&tab.buffer.focus_handle(cx), cx);
        }
    }

    pub fn activate_existing(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.document.relative == path)
        else {
            return false;
        };
        self.activate(index, window, cx);
        true
    }

    pub fn open(&mut self, document: TextDocument, window: &mut Window, cx: &mut Context<Self>) {
        let text = document.text.clone();
        self.open_tab(document, text.clone(), text, window, cx);
    }

    /// Opens a recovered draft on top of the file's saved bytes, so the tab is
    /// dirty and saving writes the draft back to the document. Returns false
    /// when the draft could not be applied because that file already has a
    /// tab with unsaved edits; the caller keeps the draft pending.
    pub fn open_recovered(
        &mut self,
        document: TextDocument,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.document.relative == document.relative)
        {
            self.activate(index, window, cx);
            let tab = &mut self.tabs[index];
            if tab.composing(window, cx) || tab.dirty(cx) {
                return false;
            }
            let current = tab.buffer.read(cx).text().to_string();
            if current != text {
                let len = current.len();
                tab.buffer.update(cx, |state, cx| {
                    state.set_selected_range(0..len, cx);
                    state.replace(text, window, cx);
                });
            }
            return true;
        }
        let saved = document.text.clone();
        self.open_tab(document, text, saved, window, cx);
        true
    }

    fn open_tab(
        &mut self,
        document: TextDocument,
        initial: String,
        saved: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.activate_existing(&document.relative, window, cx) {
            return;
        }
        let dirty = initial != saved;
        let language = document_language(&document.relative);
        let tab_size = detect_tab_size(&initial);
        let buffer = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language(language)
                .line_number(true)
                .searchable(false)
                .tab_size(tab_size)
                .soft_wrap(self.options.soft_wrap)
                .show_whitespaces(self.options.whitespace)
                .default_value(initial);
            completion::configure(&mut state, language);
            state
        });
        let edits = cx.subscribe(&buffer, |this, buffer, event: &InputEditsEvent, cx| {
            this.select_next = None;
            this.vertical_cursor = None;
            this.selection_stack.clear();
            this.selection_expanded = None;
            if let Some((_, text)) = event.edits().last()
                && let Some(tab) = this.tabs.iter_mut().find(|tab| tab.buffer == buffer)
            {
                let dirty = text != &tab.saved;
                if dirty != tab.committed_dirty {
                    tab.committed_dirty = dirty;
                    cx.notify();
                }
            }
            if let Some((_, text)) = event.edits().last() {
                let hash = text_hash(&text.to_string());
                this.maybe_restore_undo(buffer.clone(), hash, cx);
            }
            if let Some(search) = &mut this.search
                && let Some(scope) = &mut search.scope
            {
                // A find-in-selection scope is a byte range; move its ends
                // through each edit so replacements do not shrink it.
                for (edit, _) in event.edits() {
                    let delta = edit.new_end_byte as isize - edit.old_end_byte as isize;
                    let start = scope.start;
                    scope.start = if start <= edit.start_byte {
                        start
                    } else if start >= edit.old_end_byte {
                        start.saturating_add_signed(delta)
                    } else {
                        edit.start_byte
                    };
                    let end = scope.end;
                    scope.end = if end <= edit.start_byte {
                        end
                    } else if end >= edit.old_end_byte {
                        end.saturating_add_signed(delta)
                    } else {
                        edit.new_end_byte
                    };
                }
            }
            if this.search.is_some()
                && this
                    .tabs
                    .get(this.active)
                    .is_some_and(|tab| tab.buffer == buffer)
            {
                this.apply_search(false, cx);
            }
        });
        let caret = cx.observe(&buffer, |_, _, cx| cx.notify());
        let saved_crlf = document.crlf();
        self.tabs.push(DocumentTab {
            document,
            saved: Rope::from(saved),
            saved_crlf,
            buffer,
            committed_dirty: dirty,
            error: None,
            tab_size,
            _edits: edits,
            _caret: caret,
        });
        self.tab_titles.take();
        self.activate(self.tabs.len() - 1, window, cx);
    }

    /// Dirty tabs with their current text, for crash recovery.
    pub fn drafts(&self, cx: &App) -> Vec<crate::recovery::Draft> {
        self.tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.dirty(cx))
            .map(|(index, tab)| crate::recovery::Draft {
                relative: tab.document.relative.clone(),
                text: tab.buffer.read(cx).text().to_string(),
                baseline: tab.saved.to_string(),
                active: index == self.active,
            })
            .collect()
    }

    /// Every open tab in order plus the active one, for crash recovery.
    pub fn workspace(&self) -> crate::recovery::Workspace {
        crate::recovery::Workspace {
            open: self
                .tabs
                .iter()
                .map(|tab| tab.document.relative.clone())
                .collect(),
            active: self
                .tabs
                .get(self.active)
                .map(|tab| tab.document.relative.clone()),
            root: None,
        }
    }

    /// Follows a clean tab to the project-relative path it was renamed to.
    pub fn retarget(&mut self, old: &Path, new: &Path) {
        for tab in &mut self.tabs {
            if tab.document.relative == old {
                tab.document.retarget(new.to_owned());
            }
        }
        self.tab_titles.take();
    }

    /// Closes a clean tab whose file was deleted through the file list.
    pub fn close_relative(&mut self, relative: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.document.relative == relative && !tab.dirty(cx))
        {
            self.close_at(index, window, cx);
        }
    }

    pub fn has_tab(&self, relative: &Path) -> bool {
        self.tabs
            .iter()
            .any(|tab| tab.document.relative == relative)
    }

    fn cycle_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len();
        if count < 2 || self.confirming.is_some() || self.tabs[self.active].composing(window, cx) {
            return;
        }
        let index = if forward {
            (self.active + 1) % count
        } else if self.active == 0 {
            count - 1
        } else {
            self.active - 1
        };
        self.activate(index, window, cx);
    }

    fn clear_tracked_selections(&mut self) {
        self.tracked_selections.clear();
        self.tracked_active = None;
        self.tracked_text_hash = 0;
    }

    /// Restores the pre-command cursor set when an edit brings the text back
    /// to the state a line command started from.
    fn maybe_restore_undo(
        &mut self,
        buffer: Entity<EditorState>,
        hash: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(restore) = self.undo_restore.as_ref() else {
            return;
        };
        let (before, after, selections, active_range) = (
            restore.before_hash,
            restore.after_hash,
            restore.selections.clone(),
            restore.active.clone(),
        );
        if hash != before && hash != after {
            self.undo_restore = None;
            return;
        }
        if hash != before {
            return;
        }
        self.undo_restore = None;
        if !self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.buffer == buffer)
        {
            return;
        }
        let active = buffer.update(cx, |state, cx| {
            let others = selections
                .iter()
                .filter(|range| **range != active_range)
                .cloned()
                .collect::<Vec<_>>();
            if let Some(first) = others.first() {
                state.set_selected_range(first.clone(), cx);
                for range in &others[1..] {
                    state.add_selection(range.clone(), cx);
                }
                if selections.contains(&active_range) {
                    state.add_selection(active_range.clone(), cx);
                }
            } else {
                state.set_selected_range(active_range.clone(), cx);
            }
            state.selected_range()
        });
        self.tracked_selections = selections;
        self.tracked_active = Some(active);
        self.tracked_text_hash = hash;
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_tracked_selections();
        self.undo_restore = None;
        self.select_next = None;
        self.vertical_cursor = None;
        self.selection_stack.clear();
        self.selection_expanded = None;
        if index != self.active {
            if let Some(collection) = self
                .search
                .as_mut()
                .and_then(|search| search.decorations.take())
            {
                collection.dispose(cx);
            }
            if let Some(search) = &mut self.search {
                search.scope = None;
            }
        }
        self.active = index;
        self.confirming = None;
        self.tab_scroll.scroll_to_item(index);
        if self.search.is_some() {
            self.apply_search(false, cx);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.save_at(self.active, window, cx)
    }

    /// Saves every tab with unsaved changes. A failing tab reports its own
    /// error and keeps the rest of the save running.
    fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.read_only {
            return self.save_at(self.active, window, cx);
        }
        let dirty = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.dirty(cx))
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        let mut saved = true;
        for index in dirty {
            saved &= self.save_at(index, window, cx);
        }
        saved
    }

    fn save_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.read_only {
            if let Some(tab) = self.tabs.get_mut(index) {
                tab.error = Some(t("editor.locked_save"));
                window.focus(&tab.buffer.focus_handle(cx), cx);
            }
            cx.notify();
            return false;
        }
        let Some(tab) = self.tabs.get_mut(index) else {
            return false;
        };
        if tab.composing(window, cx) {
            tab.error = Some(tf(
                "editor.save_failed_composing",
                &[("path", &tab.document.relative.display().to_string())],
            ));
            window.focus(&tab.buffer.focus_handle(cx), cx);
            cx.notify();
            return false;
        }
        let text = tab.buffer.read(cx).text().clone();
        match self.project.save_text(&mut tab.document, &text.to_string()) {
            Ok(()) => {
                tab.saved = text;
                tab.saved_crlf = tab.document.crlf();
                tab.committed_dirty = false;
                tab.error = None;
                cx.emit(DocumentSaved(tab.document.relative.clone()));
                cx.notify();
                true
            }
            Err(error) => {
                tab.error = Some(save_error_message(&tab.document.relative, &error));
                cx.notify();
                false
            }
        }
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close_at(self.active, window, cx);
    }

    fn request_close_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if self.confirming.is_some() {
            self.focus_active(window, cx);
            return;
        }
        if tab.composing(window, cx) {
            window.focus(&tab.buffer.focus_handle(cx), cx);
            cx.notify();
        } else if tab.dirty(cx) {
            let confirming = tab.buffer.entity_id();
            // Move through the normal activation path so the find state,
            // decorations, and scope follow the background tab.
            self.activate(index, window, cx);
            self.confirming = Some(confirming);
            self.tab_scroll.scroll_to_item(index);
            self.focus_active(window, cx);
            cx.notify();
        } else {
            self.close_at(index, window, cx);
        }
    }

    fn close_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let removed_active = index == self.active;
        self.tabs.remove(index);
        self.tab_titles.take();
        self.confirming = None;
        if removed_active {
            // The replacement tab can keep the same numeric index, so clear
            // the previous tab's search state explicitly.
            if let Some(collection) = self
                .search
                .as_mut()
                .and_then(|search| search.decorations.take())
            {
                collection.dispose(cx);
            }
            if let Some(search) = &mut self.search {
                search.scope = None;
            }
        }
        if self.has_tabs() {
            if index < self.active {
                self.active -= 1;
            }
            self.activate(self.active.min(self.tabs.len() - 1), window, cx);
        } else {
            self.active = 0;
            self.search = None;
            cx.notify();
        }
    }

    fn cancel_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    fn close_prompt(&self, id: EntityId, cx: &Context<Self>) -> Div {
        div()
            .key_context("ViceEditorConfirm")
            .on_action(
                cx.listener(|this, _: &CancelClose, window, cx| this.cancel_close(window, cx)),
            )
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(t("editor.confirm_close"))
            .child(
                Button::new("editor-cancel")
                    .compact()
                    .label(t("editor.cancel"))
                    .track_focus(&self.cancel_focus)
                    .on_click(cx.listener(|this, _, window, cx| this.cancel_close(window, cx))),
            )
            .child(
                Button::new("editor-discard")
                    .compact()
                    .label(t("editor.discard"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.confirming == Some(id) {
                            this.close_at(this.active, window, cx);
                        }
                    })),
            )
            .child(
                Button::new("editor-save-close")
                    .compact()
                    .primary()
                    .label(t("editor.save_close"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.confirming == Some(id) && this.save(window, cx) {
                            this.close_at(this.active, window, cx);
                        }
                    })),
            )
    }
}

// Longest to shortest, ending with the filename itself.
fn path_suffixes(path: &Path) -> impl Iterator<Item = &Path> {
    let mut parts = path.components();
    std::iter::from_fn(move || {
        let suffix = parts.as_path();
        parts.next()?;
        Some(suffix)
    })
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .key_context("ViceEditor")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                if event.keystroke.key == "escape" {
                    this.clear_tracked_selections();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.clear_tracked_selections()),
            )
            .on_action(
                cx.listener(|this, _: &PreviousTab, window, cx| this.cycle_tab(false, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(true, window, cx)),
            )
            .on_action(cx.listener(|this, _: &SaveDocument, window, cx| {
                if this.save(window, cx) && this.confirming.is_some() {
                    this.cancel_close(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SaveAllDocuments, window, cx| {
                if this.save_all(window, cx) && this.confirming.is_some() {
                    this.cancel_close(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| this.request_close(window, cx)))
            .on_action(
                cx.listener(|this, _: &GoToLine, window, cx| this.open_line_prompt(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &Search, window, cx| this.open_search(false, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &Replace, window, cx| this.open_search(true, window, cx)),
            )
            .on_action(cx.listener(|this, _: &SelectNextOccurrence, window, cx| {
                this.select_next_occurrence(window, cx)
            }))
            .on_action(cx.listener(|this, _: &AddCursorAbove, window, cx| {
                this.add_vertical_cursor(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &AddCursorBelow, window, cx| {
                this.add_vertical_cursor(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowCompletions, window, cx| {
                this.show_completions(window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectLine, window, cx| this.select_line(window, cx)))
            .on_action(cx.listener(|this, _: &GoToMatchingBracket, window, cx| {
                this.goto_matching_bracket(window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToEnclosingBracket, window, cx| {
                this.goto_enclosing_bracket(window, cx)
            }))
            .on_action(cx.listener(|this, _: &JoinLines, window, cx| this.join_lines(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleFold, _, cx| this.toggle_fold(cx)))
            .on_action(cx.listener(|this, _: &ExpandSelection, window, cx| {
                this.expand_selection(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShrinkSelection, window, cx| {
                this.shrink_selection(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &FindNext, window, cx| this.find_step(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &FindPrevious, window, cx| this.find_step(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &FoldAll, _, cx| this.fold_all(cx)))
            .on_action(cx.listener(|this, _: &UnfoldAll, _, cx| this.unfold_all(cx)))
            .on_action(cx.listener(|this, _: &ToggleLineEndings, window, cx| {
                this.toggle_line_endings(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToggleComment, window, cx| this.toggle_comment(window, cx)),
            )
            .on_action(cx.listener(|this, _: &MoveLineUp, window, cx| {
                this.line_command(lines::move_up, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveLineDown, window, cx| {
                this.line_command(lines::move_down, window, cx)
            }))
            .on_action(cx.listener(|this, _: &DuplicateLine, window, cx| {
                this.line_command(
                    |text, selection| Some(lines::duplicate(text, selection)),
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &DeleteLine, window, cx| {
                this.line_command(
                    |text, selection| Some(lines::delete(text, selection)),
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ToggleSoftWrap, window, cx| {
                let options = ViewOptions {
                    soft_wrap: !this.options.soft_wrap,
                    ..this.options
                };
                this.set_options(options, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleWhitespace, window, cx| {
                let options = ViewOptions {
                    whitespace: !this.options.whitespace,
                    ..this.options
                };
                this.set_options(options, window, cx);
            }))
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground);
        let Some(active) = self.tabs.get(self.active) else {
            return root.child(div().p_3().child(t("editor.empty")));
        };
        let path = active.document.relative.display().to_string();
        let composing = active.composing(window, cx);
        let mut status = t(if composing {
            "editor.composing"
        } else if active.dirty(cx) {
            "editor.unsaved"
        } else {
            "editor.saved"
        });
        if self.read_only {
            status.push_str("  ·  ");
            status.push_str(&t("editor.readonly"));
        }
        let tabs = TabBar::new("editor-tabs")
            .flex_none()
            .min_w_0()
            .small()
            .menu(true)
            .max_width(px(220.))
            .track_scroll(&self.tab_scroll)
            .selected_index(self.active)
            .children(self.tabs.iter().zip(self.tab_titles()).map(|(tab, title)| {
                let relative = tab.document.relative.clone();
                let path = relative.display().to_string();
                let (label, accessible) = if tab.committed_dirty {
                    (
                        format!("● {title}"),
                        tf("editor.tab_unsaved", &[("path", &path)]),
                    )
                } else {
                    (title.clone(), path)
                };
                Tab::new()
                    .label(label)
                    .aria_label(accessible)
                    .child(menu::tab_menu(
                        tab,
                        self.confirming.is_none() && !composing,
                        cx,
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_existing(&relative, window, cx);
                    }))
            }));
        let controls = if let Some(id) = self.confirming {
            self.close_prompt(id, cx)
        } else if let Some(prompt) = &self.line_prompt {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .on_action(
                    cx.listener(|this, _: &Escape, window, cx| this.close_line_prompt(window, cx)),
                )
                .child(t("editor.goto_line"))
                .child(
                    Input::new(&prompt.input)
                        .id("editor-goto-line")
                        .aria_label(t("editor.goto_line"))
                        .small()
                        .w(px(200.)),
                )
                .children(
                    prompt
                        .error
                        .clone()
                        .map(|error| div().text_color(cx.theme().warning).child(error)),
                )
        } else {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("editor-save")
                        .compact()
                        .disabled(self.read_only)
                        .label(t("editor.save"))
                        .tooltip(if self.read_only {
                            t("editor.locked_save")
                        } else {
                            t("editor.save_tip")
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save(window, cx);
                        })),
                )
                .child(
                    Button::new("editor-save-all")
                        .compact()
                        .disabled(self.read_only || !self.is_dirty(cx))
                        .label(t("editor.save_all"))
                        .tooltip(t("editor.save_all_tip"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save_all(window, cx);
                        })),
                )
                .child(
                    Button::new("editor-close")
                        .compact()
                        .label(t("editor.close_tab"))
                        .tooltip(t("editor.close_tab_tip"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.request_close(window, cx)),
                        ),
                )
        };
        root.child(tabs)
            .when_some(self.search.as_ref(), |root, search| {
                root.child(self.search_bar(search, cx))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .p_2()
                    .child(self.text_area(active, &path, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_sm()
                    .child({
                        let state = active.buffer.read(cx);
                        let position = state.cursor_position();
                        let selected = state.selected_text().len_chars();
                        let mut caret = tf(
                            "editor.position",
                            &[
                                ("line", &(position.line + 1).to_string()),
                                ("column", &(position.character + 1).to_string()),
                            ],
                        );
                        if selected > 0 {
                            caret.push_str(&tf(
                                "editor.selected",
                                &[("count", &selected.to_string())],
                            ));
                        }
                        let document = &active.document;
                        let tab_size = active.tab_size;
                        let format = [
                            caret,
                            format!(
                                "{} {}",
                                if tab_size.hard_tabs { "Tabs" } else { "Spaces" },
                                tab_size.tab_size
                            ),
                            document_kind(&document.relative),
                            if document.has_bom() {
                                "UTF-8 BOM".to_owned()
                            } else {
                                "UTF-8".to_owned()
                            },
                            status,
                        ]
                        .join("  ·  ");
                        div()
                            .id("editor-status")
                            .role(Role::Status)
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().flex_1().min_w_0().truncate().child(path.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format),
                            )
                            .child(
                                Button::new("editor-line-endings")
                                    .compact()
                                    .ghost()
                                    .label(if document.crlf() { "CRLF" } else { "LF" })
                                    .tooltip(t("editor.toggle_line_endings"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_line_endings(window, cx)
                                    })),
                            )
                    })
                    .when_some(active.error.as_ref(), |bar, error| {
                        bar.child(
                            div()
                                .id("editor-error")
                                .test_support()
                                .role(Role::Alert)
                                .text_color(cx.theme().danger)
                                .child(error.clone()),
                        )
                    })
                    .child(controls),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DocumentSaved, Editor, MAX_SEARCH_MATCHES, batch_line_edit, ranges_from_regex_with_limit,
        select_line_range, whole_lines,
    };
    use gpui_kit::{
        AnyWindowHandle, AppContext, Entity, EntityInputHandler, TestAppContext, VisualTestContext,
        WindowOptions, test::TestWindowExt,
    };
    use std::{cell::RefCell, fs, path::Path, rc::Rc};
    use vice_core::Project;

    fn open_editor(
        cx: &mut TestAppContext,
        project: &Project,
        relative: &Path,
    ) -> (AnyWindowHandle, Entity<Editor>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let view = cx.new(|cx| Editor::new(project.clone(), Default::default(), cx));
                view.update(cx, |editor, cx| {
                    editor.open(project.open_text(relative).unwrap(), window, cx);
                });
                view
            })
            .unwrap()
        })
    }

    #[test]
    fn supported_extensions_produce_colored_tokens_in_both_themes() {
        use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};
        use gpui_kit::component::input::Rope;

        for (filename, source, token) in [
            ("config.JSON", r#"{"distance": 42}"#, "42"),
            ("assets.toml", "atlas = \"harbor\"", "harbor"),
            ("spawn.Lua", "local model = 7", "local"),
            ("handling.meta", "<Item type=\"CHandlingData\">", "Item"),
            ("vehicles.yml", "name: adder", "name"),
        ] {
            let mut parser = SyntaxHighlighter::new(super::document_language(Path::new(filename)));
            assert!(parser.update(None, &Rope::from(source), None));
            let start = source.find(token).unwrap();
            for theme in [
                HighlightTheme::default_dark(),
                HighlightTheme::default_light(),
            ] {
                assert!(
                    parser
                        .styles(&(0..source.len()), &*theme)
                        .iter()
                        .any(|(range, style)| { range.contains(&start) && style.color.is_some() }),
                    "missing color for {token} in {filename}"
                );
            }
        }
        assert_eq!(super::document_language(Path::new("notes.txt")), "text");
    }

    #[test]
    fn whole_word_and_regex_ranges_follow_the_mode() {
        use super::{SearchMode, search_matches_for};

        let text = "cat scatter cat";
        assert_eq!(
            search_matches_for(text, SearchMode::WholeWord, "cat", false)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            search_matches_for(text, SearchMode::Regex, r"\bcat\b", false)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            search_matches_for(text, SearchMode::Regex, "c.t", false)
                .unwrap()
                .len(),
            3
        );
        assert_eq!(
            search_matches_for(text, SearchMode::WholeWord, "CAT", false)
                .unwrap()
                .len(),
            0
        );
        assert_eq!(
            search_matches_for(text, SearchMode::WholeWord, "CAT", true)
                .unwrap()
                .len(),
            2
        );
        assert!(search_matches_for(text, SearchMode::Regex, "[", false).is_err());
    }

    #[test]
    fn regex_replacements_expand_capture_groups() {
        use super::{SearchMode, expand_replacement, search_pattern};

        let regex = search_pattern(SearchMode::Regex, r"(\w+) (\w+)", false)
            .unwrap()
            .unwrap();
        assert_eq!(
            expand_replacement(Some(&regex), "first last", &(0..10), "$2 $1"),
            "last first"
        );
        assert_eq!(
            expand_replacement(None, "first last", &(0..10), "$2 $1"),
            "$2 $1"
        );
    }

    #[gpui_kit::test]
    fn regex_replace_all_expands_capture_groups(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("notes.txt");
        fs::write(project.root.join(relative), "first last\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let mut view = VisualTestContext::from_window(handle, cx);
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| window.press("ctrl-f", cx));
        view.update(|window, cx| window.input(r"(\w+) (\w+)", cx));
        view.update(|window, cx| window.click("editor-find-regex", cx));
        view.update(|window, cx| window.press("ctrl-h", cx));
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| window.input("$2 $1", cx));
        view.update(|window, cx| window.click("editor-replace-all", cx));
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(
                editor.read(cx).tabs[0].buffer.read(cx).text().to_string(),
                "last first\n"
            )
        });
    }

    #[gpui_kit::test]
    fn whole_word_and_regex_modes_filter_and_replace(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("notes.txt");
        fs::write(project.root.join(relative), "cat scatter cat\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let mut view = VisualTestContext::from_window(handle, cx);
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| window.press("ctrl-f", cx));
        view.update(|window, cx| window.input("cat", cx));
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(editor.read(cx).search_matches(cx), 3));

        view.update(|window, cx| window.click("editor-find-word", cx));
        cx.read(|cx| assert_eq!(editor.read(cx).search_matches(cx), 2));
        view.update(|window, cx| window.click("editor-find-regex", cx));
        cx.read(|cx| assert_eq!(editor.read(cx).search_matches(cx), 3));
        view.update(|window, cx| window.click("editor-find-word", cx));
        cx.read(|cx| assert_eq!(editor.read(cx).search_matches(cx), 2));

        view.update(|window, cx| window.press("ctrl-h", cx));
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| window.input("dog", cx));
        view.update(|window, cx| window.click("editor-replace-all", cx));
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(
                editor.read(cx).tabs[0].buffer.read(cx).text().to_string(),
                "dog scatter dog\n"
            )
        });

        view.update(|window, cx| window.click("editor-find-regex", cx));
        view.update(|window, cx| {
            window.press("ctrl-a", cx);
            window.input("[", cx);
            window.render_frame(cx);
        });
        cx.read(|cx| assert_eq!(editor.read(cx).search_matches(cx), 0));
        assert!(view.debug_bounds("editor-search-error").is_some());
    }

    #[gpui_kit::test]
    fn search_in_selection_and_select_all_matches(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("notes.txt");
        fs::write(project.root.join(relative), "alpha beta alpha\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        editor.update(cx, |editor, cx| {
            editor.tabs[0]
                .buffer
                .update(cx, |state, cx| state.set_selected_range(0..5, cx));
        });
        let mut view = VisualTestContext::from_window(handle, cx);
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| window.press("ctrl-f", cx));
        view.update(|window, cx| window.input("alpha", cx));
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(editor.read(cx).search_matches(cx), 2));

        view.update(|window, cx| window.click("editor-find-selection", cx));
        cx.read(|cx| assert_eq!(editor.read(cx).search_matches(cx), 1));
        view.update(|window, cx| window.click("editor-find-selection", cx));
        cx.read(|cx| assert_eq!(editor.read(cx).search_matches(cx), 2));

        view.update(|window, cx| {
            editor.update(cx, |editor, cx| editor.select_all_matches(window, cx));
            window.input("X", cx);
        });
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(
                editor.read(cx).tabs[0].buffer.read(cx).text().to_string(),
                "X beta X\n"
            )
        });
    }

    #[gpui_kit::test]
    fn search_history_recalls_previous_queries(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("notes.txt");
        fs::write(project.root.join(relative), "alpha beta gamma\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let mut view = VisualTestContext::from_window(handle, cx);
        let query = |cx: &mut TestAppContext| {
            cx.read(|cx| {
                editor
                    .read(cx)
                    .search
                    .as_ref()
                    .expect("search")
                    .query
                    .read(cx)
                    .value()
                    .to_string()
            })
        };
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| window.press("ctrl-f", cx));
        view.update(|window, cx| window.input("alpha", cx));
        view.update(|window, cx| window.press("enter", cx));
        view.update(|window, cx| window.press("ctrl-a", cx));
        view.update(|window, cx| window.input("beta", cx));
        view.update(|window, cx| window.press("enter", cx));
        view.update(|window, cx| window.press("ctrl-a", cx));
        view.update(|window, cx| window.input("gamma", cx));
        view.update(|window, cx| window.press("up", cx));
        assert_eq!(query(cx), "beta");
        view.update(|window, cx| window.press("up", cx));
        assert_eq!(query(cx), "alpha");
        view.update(|window, cx| window.press("down", cx));
        assert_eq!(query(cx), "beta");
        view.update(|window, cx| window.press("down", cx));
        assert_eq!(query(cx), "gamma");

        view.update(|window, cx| window.press("escape", cx));
        view.update(|window, cx| window.press("ctrl-f", cx));
        view.update(|window, cx| window.press("up", cx));
        assert_eq!(query(cx), "gamma");
    }

    #[test]
    fn indentation_is_detected_from_the_document() {
        use super::detect_tab_size;

        assert!(detect_tab_size("\tfoo\n\tbar\n").hard_tabs);
        assert_eq!(detect_tab_size("\tfoo\n\tbar\n").tab_size, 4);
        assert!(!detect_tab_size("    foo\n    bar\n").hard_tabs);
        assert_eq!(detect_tab_size("    foo\n    bar\n").tab_size, 4);
        assert_eq!(detect_tab_size("  foo\n  bar\n").tab_size, 2);
        assert_eq!(detect_tab_size("foo\nbar\n").tab_size, 4);
    }

    #[gpui_kit::test]
    fn select_next_occurrence_adds_multiple_cursors(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("notes.txt");
        fs::write(project.root.join(relative), "foo bar foo baz foo\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let mut view = VisualTestContext::from_window(handle, cx);
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| {
            window.press("ctrl-d", cx);
            window.press("ctrl-d", cx);
            window.press("ctrl-d", cx);
            window.input("X", cx);
        });
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(
                editor.read(cx).tabs[0].buffer.read(cx).text().to_string(),
                "X bar X baz X\n"
            )
        });
    }

    #[gpui_kit::test]
    fn toggling_line_endings_saves_crlf(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("notes.txt");
        fs::write(project.root.join(relative), "a\nb\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let mut view = VisualTestContext::from_window(handle, cx);
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| {
            window.press("ctrl-shift-l", cx);
            window.press("ctrl-s", cx);
        });
        cx.run_until_parked();
        assert_eq!(
            fs::read(project.root.join(relative)).unwrap(),
            b"a\r\nb\r\n"
        );
        cx.read(|cx| assert!(!editor.read(cx).tabs[0].dirty(cx)));
    }

    #[gpui_kit::test]
    fn find_and_replace_updates_the_active_document(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("notes.txt");
        fs::write(project.root.join(relative), "alpha beta alpha\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let mut view = VisualTestContext::from_window(handle, cx);
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| window.press("ctrl-f", cx));
        view.update(|window, cx| window.render_frame(cx));
        assert!(view.debug_bounds("editor-find-bar").is_some());

        view.update(|window, cx| window.input("alpha", cx));
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(editor.read(cx).search_matches(cx), 2));

        view.update(|window, cx| window.press("ctrl-h", cx));
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| window.input("gamma", cx));
        view.update(|window, cx| window.click("editor-replace-all", cx));
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(
                editor.read(cx).tabs[0].buffer.read(cx).text().to_string(),
                "gamma beta gamma\n"
            )
        });

        view.update(|window, cx| window.press("escape", cx));
        cx.read(|cx| assert!(editor.read(cx).search.is_none()));
    }

    #[gpui_kit::test]
    fn line_shortcuts_comment_move_duplicate_delete_and_jump(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("spawn.lua");
        fs::write(
            project.root.join(relative),
            "local a = 1
local b = 2
print(a)
",
        )
        .unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let text = |cx: &mut TestAppContext| {
            cx.read(|cx| editor.read(cx).tabs[0].buffer.read(cx).text().to_string())
        };
        let press = |cx: &mut TestAppContext, keys: &str| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.press(keys, cx);
            })
            .unwrap();
        };
        // The caret starts on line 1.
        press(cx, "ctrl-/");
        assert_eq!(
            text(cx),
            "-- local a = 1
local b = 2
print(a)
"
        );
        press(cx, "ctrl-/");
        assert_eq!(
            text(cx),
            "local a = 1
local b = 2
print(a)
"
        );
        press(cx, "alt-down");
        assert_eq!(
            text(cx),
            "local b = 2
local a = 1
print(a)
"
        );
        press(cx, "ctrl-shift-d");
        assert_eq!(
            text(cx),
            "local b = 2
local a = 1
local a = 1
print(a)
"
        );
        press(cx, "ctrl-shift-k");
        assert_eq!(
            text(cx),
            "local b = 2
local a = 1
print(a)
"
        );
        press(cx, "ctrl-z");
        assert_eq!(
            text(cx),
            "local b = 2
local a = 1
local a = 1
print(a)
"
        );
        press(cx, "ctrl-g");
        cx.update_window(handle, |_, window, cx| {
            window.input("4:3", cx);
            assert_eq!(
                editor
                    .read(cx)
                    .line_prompt
                    .as_ref()
                    .unwrap()
                    .input
                    .read(cx)
                    .value()
                    .as_ref(),
                "4:3"
            );
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let state = editor.read(cx).tabs[0].buffer.read(cx);
            assert_eq!(state.cursor_position(), lsp_types::Position::new(3, 2));
            assert!(editor.read(cx).line_prompt.is_none());
        })
        .unwrap();
        // Alt+Z wraps long lines and reports the change for the preferences.
        let changes = Rc::new(RefCell::new(Vec::new()));
        let seen = changes.clone();
        cx.update(|cx| {
            cx.subscribe(&editor, move |_, event: &super::ViewOptionsChanged, _| {
                seen.borrow_mut().push(event.0)
            })
            .detach()
        });
        press(cx, "alt-z");
        assert_eq!(
            *changes.borrow(),
            [super::ViewOptions {
                soft_wrap: true,
                whitespace: false
            }]
        );
        assert!(editor.read_with(cx, |editor, _| editor.options.soft_wrap));
    }

    #[gpui_kit::test]
    fn tab_accepts_a_local_suggestion_and_otherwise_indents(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("enabled.JSON");
        let file = project.root.join(relative);
        fs::write(&file, "").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                editor.read(cx).tabs[0]
                    .buffer
                    .read(cx)
                    .language_name()
                    .as_ref(),
                "json"
            );
            window.press("tab", cx);
            window.input("tru", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.press("tab", cx);
            assert_eq!(editor.read(cx).tabs[0].buffer.read(cx).text(), "    true");
            window.press("ctrl-s", cx);
        })
        .unwrap();
        assert_eq!(fs::read_to_string(file).unwrap(), "    true");
    }

    #[test]
    fn select_line_covers_whole_lines_and_extends_down() {
        let text = "a\nb\nc\n";
        let line = super::select_line_range(text, &(2..2));
        assert_eq!(line, 2..4);
        assert_eq!(super::select_line_range(text, &line), 2..6);
        assert_eq!(super::select_line_range("a\nb", &(2..2)), 2..3);
    }

    #[test]
    fn bracket_helpers_ignore_quotes_and_find_pairs() {
        let text = "a (b [c] d) e \"(\"";
        assert!(super::bracket_pairs(text).contains(&(2, 10)));
        assert!(super::bracket_pairs(text).contains(&(5, 7)));
        assert_eq!(super::matching_bracket(text, 2), Some(10));
        assert_eq!(super::matching_bracket(text, 10), Some(2));
        assert_eq!(super::matching_bracket(text, 5), Some(7));
        assert_eq!(super::matching_bracket(text, 12), None);
        let comment = "foo -- don't (bar)";
        assert!(super::bracket_pairs(comment).contains(&(13, 17)));
    }

    #[test]
    fn expand_selection_walks_words_brackets_and_lines() {
        let text = "{\"key\": [1, 2]}\n";
        let word = super::expand_range(text, &(9..9), 9).unwrap();
        assert_eq!(word, 9..10);
        let pair = super::expand_range(text, &word, 9).unwrap();
        assert_eq!(pair, 8..14);
        let outer = super::expand_range(text, &pair, 9).unwrap();
        assert_eq!(outer, 0..15);
        let line = super::expand_range(text, &outer, 9).unwrap();
        assert_eq!(line, 0..16);
        assert_eq!(super::expand_range(text, &line, 9), None);
        assert_eq!(super::shrink_range(text, &(0..15)), Some(1..14));
    }

    #[gpui_kit::test]
    fn fold_all_and_unfold_all_control_the_display_map(cx: &mut TestAppContext) {
        use gpui_kit::component::input::FoldRange;

        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("block.json");
        fs::write(project.root.join(relative), "{\n  \"a\": 1\n}\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let buffer = editor.read_with(cx, |editor, _| editor.tabs[0].buffer.clone());
        cx.update_window(handle, |_, window, cx| {
            buffer.update(cx, |state, cx| {
                state.apply_highlighter_fold_candidates(vec![FoldRange::new(0, 2)], cx)
            });
            editor.update(cx, |editor, cx| editor.fold_all(cx));
            assert!(buffer.update(cx, |state, cx| {
                state.unfold_at(lsp_types::Position::new(1, 0), cx)
            }));
            editor.update(cx, |editor, cx| editor.fold_all(cx));
            editor.update(cx, |editor, cx| editor.unfold_all(cx));
            assert!(!buffer.update(cx, |state, cx| {
                state.unfold_at(lsp_types::Position::new(1, 0), cx)
            }));
            window.render_frame(cx);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn alt_l_selects_the_current_line_and_extends_down(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("lines.txt");
        fs::write(project.root.join(relative), "a\nb\nc\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("down", cx);
            window.press("alt-l", cx);
        })
        .unwrap();
        assert_eq!(
            editor.read_with(cx, |editor, cx| editor.tabs[0]
                .buffer
                .read(cx)
                .selected_text()
                .to_string()),
            "b\n"
        );
        cx.update_window(handle, |_, window, cx| window.press("alt-l", cx))
            .unwrap();
        assert_eq!(
            editor.read_with(cx, |editor, cx| editor.tabs[0]
                .buffer
                .read(cx)
                .selected_text()
                .to_string()),
            "b\nc\n"
        );
    }

    #[gpui_kit::test]
    fn bracket_jump_and_smart_selection_work(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("brackets.txt");
        fs::write(project.root.join(relative), "a (b) c").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let buffer = editor.read_with(cx, |editor, _| editor.tabs[0].buffer.clone());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            buffer.update(cx, |state, cx| {
                state.set_cursor_position(lsp_types::Position::new(0, 2), window, cx)
            });
            window.press("ctrl-m", cx);
            assert_eq!(buffer.read(cx).cursor(), 4);
            buffer.update(cx, |state, cx| {
                state.set_cursor_position(lsp_types::Position::new(0, 3), window, cx)
            });
            window.press("ctrl-shift-down", cx);
            assert_eq!(buffer.read(cx).selected_text().to_string(), "b");
            window.press("ctrl-shift-down", cx);
            assert_eq!(buffer.read(cx).selected_text().to_string(), "(b)");
            window.press("ctrl-shift-up", cx);
            assert_eq!(buffer.read(cx).selected_text().to_string(), "b");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn f3_finds_matches_with_the_last_query(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("words.txt");
        fs::write(project.root.join(relative), "alpha beta beta\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        editor.update(cx, |editor, _| editor.search_history = vec!["beta".into()]);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("f3", cx);
        })
        .unwrap();
        assert_eq!(
            editor.read_with(cx, |editor, cx| editor.tabs[0]
                .buffer
                .read(cx)
                .selected_text()
                .to_string()),
            "beta"
        );
        let first = editor.read_with(cx, |editor, cx| {
            assert_eq!(
                editor.search.as_ref().and_then(|search| search.current),
                Some(0)
            );
            editor.tabs[0].buffer.read(cx).selected_range().start
        });
        cx.update_window(handle, |_, window, cx| window.press("f3", cx))
            .unwrap();
        let second = editor.read_with(cx, |editor, cx| {
            assert_eq!(
                editor.search.as_ref().and_then(|search| search.current),
                Some(1)
            );
            editor.tabs[0].buffer.read(cx).selected_range().start
        });
        assert!(second > first);
    }

    #[gpui_kit::test]
    fn toggle_fold_switches_the_candidate_under_the_caret(cx: &mut TestAppContext) {
        use gpui_kit::component::input::FoldRange;

        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("fold.json");
        fs::write(project.root.join(relative), "{\n  \"a\": 1\n}\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let buffer = editor.read_with(cx, |editor, _| editor.tabs[0].buffer.clone());
        cx.update_window(handle, |_, window, cx| {
            buffer.update(cx, |state, cx| {
                state.apply_highlighter_fold_candidates(vec![FoldRange::new(0, 2)], cx);
                state.set_cursor_position(lsp_types::Position::new(0, 0), window, cx);
            });
            editor.update(cx, |editor, cx| editor.fold_all(cx));
            editor.update(cx, |editor, cx| editor.toggle_fold(cx));
            assert!(!buffer.update(cx, |state, cx| {
                state.unfold_at(lsp_types::Position::new(1, 0), cx)
            }));
            editor.update(cx, |editor, cx| editor.toggle_fold(cx));
            assert!(buffer.update(cx, |state, cx| {
                state.unfold_at(lsp_types::Position::new(1, 0), cx)
            }));
            window.render_frame(cx);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn enclosing_bracket_and_join_lines_work(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("nested.txt");
        fs::write(project.root.join(relative), "a (b (c)) d\n  tail").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let buffer = editor.read_with(cx, |editor, _| editor.tabs[0].buffer.clone());
        cx.update_window(handle, |_, window, cx| {
            buffer.update(cx, |state, cx| {
                state.set_cursor_position(lsp_types::Position::new(0, 6), window, cx)
            });
            window.press("ctrl-shift-\\", cx);
            assert_eq!(buffer.read(cx).cursor(), 5);
            window.press("ctrl-shift-\\", cx);
            assert_eq!(buffer.read(cx).cursor(), 2);
            window.press("end", cx);
            window.press("ctrl-shift-j", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            buffer.read_with(cx, |state, _| state.text().to_string()),
            "a (b (c)) d tail"
        );
    }

    #[gpui_kit::test]
    fn ctrl_alt_down_adds_cursors_at_the_same_column(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("rows.txt");
        fs::write(project.root.join(relative), "a\nb\nc\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("ctrl-alt-up", cx);
            window.press("ctrl-alt-down", cx);
            window.press("ctrl-alt-down", cx);
            window.input("x", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            editor.read_with(cx, |editor, cx| editor.tabs[0]
                .buffer
                .read(cx)
                .text()
                .to_string()),
            "xa\nxb\nxc\n"
        );
    }

    #[gpui_kit::test]
    fn show_completions_inserts_the_selected_word_on_enter(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("data.JSON");
        let file = project.root.join(relative);
        fs::write(&file, "").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.input("tru", cx);
            window.press("ctrl-alt-space", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let menu = editor.read(cx).tabs[0]
                .buffer
                .read(cx)
                .completion_menu_state();
            assert!(menu.open);
            assert_eq!(menu.items[0].label, "true");
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            editor.read_with(cx, |editor, cx| editor.tabs[0]
                .buffer
                .read(cx)
                .text()
                .to_string()),
            "true"
        );
    }

    #[gpui_kit::test]
    fn save_all_writes_every_dirty_tab(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let paths = [Path::new("one.txt"), Path::new("two.txt")];
        for path in paths {
            fs::write(project.root.join(path), "a").unwrap();
        }
        let (handle, _editor) = cx.update(|cx| {
            gpui_kit::init(cx);
            super::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let editor = cx.new(|cx| Editor::new(project.clone(), Default::default(), cx));
                editor.update(cx, |editor, cx| {
                    for path in paths {
                        editor.open(project.open_text(path).unwrap(), window, cx);
                    }
                });
                editor
            })
            .unwrap()
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("end", cx);
            window.input("2", cx);
            window.press("ctrl-pageup", cx);
            window.press("end", cx);
            window.input("1", cx);
            window.press("ctrl-shift-s", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            fs::read_to_string(project.root.join(paths[0])).unwrap(),
            "a1"
        );
        assert_eq!(
            fs::read_to_string(project.root.join(paths[1])).unwrap(),
            "a2"
        );
    }

    #[gpui_kit::test]
    fn cycling_same_named_tabs_keeps_drafts_and_folder_context(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let paths = [
            Path::new("day/maps/scene.ini"),
            Path::new("night/maps/scene.ini"),
            Path::new("scene.ini"),
        ];
        for path in paths {
            let file = project.root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "original").unwrap();
        }
        let (handle, editor) = cx.update(|cx| {
            gpui_kit::init(cx);
            super::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let editor = cx.new(|cx| Editor::new(project.clone(), Default::default(), cx));
                editor.update(cx, |editor, cx| {
                    editor.open(project.open_text(paths[0]).unwrap(), window, cx);
                    assert_eq!(editor.tab_titles(), ["scene.ini"]);
                    for path in &paths[1..] {
                        editor.open(project.open_text(path).unwrap(), window, cx);
                    }
                });
                editor
            })
            .unwrap()
        });
        cx.update_window(handle, |_, window, cx| {
            assert_eq!(
                editor.read(cx).tab_titles(),
                [
                    format!("scene.ini · {}", paths[0].parent().unwrap().display()),
                    format!("scene.ini · {}", paths[1].parent().unwrap().display()),
                    "scene.ini · .".to_owned(),
                ]
            );
            window.press("ctrl-pagedown", cx);
            assert_eq!(editor.read(cx).active, 0);
            window.press("end", cx);
            window.input(" draft", cx);
            window.press("ctrl-w", cx);
            window.press("ctrl-pagedown", cx);
            assert_eq!(editor.read(cx).active, 0);
            assert!(editor.read(cx).confirming.is_some());
            window.press("escape", cx);
            window.press("ctrl-pageup", cx);
            assert_eq!(editor.read(cx).active, 2);
            window.press("ctrl-w", cx);
            assert_eq!(editor.read(cx).active, 1);
            window.press("ctrl-w", cx);
            assert_eq!(editor.read(cx).tab_titles(), ["scene.ini"]);
            assert_eq!(
                editor.read(cx).tabs[0].buffer.read(cx).text(),
                "original draft"
            );
            window.press("ctrl-s", cx);
        })
        .unwrap();
        assert_eq!(
            fs::read_to_string(project.root.join(paths[0])).unwrap(),
            "original draft"
        );
        assert_eq!(
            fs::read_to_string(project.root.join(paths[1])).unwrap(),
            "original"
        );
    }

    #[gpui_kit::test]
    fn save_after_file_disappears_keeps_the_draft_for_retry(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("maps").join("café.txt");
        let path = project.root.join(&relative);
        fs::create_dir(path.parent().unwrap()).unwrap();
        fs::write(&path, "original").unwrap();
        let (handle, editor) = open_editor(cx, &project, &relative);
        let saved = Rc::new(RefCell::new(Vec::new()));
        let _subscription = cx.update(|cx| {
            let saved = saved.clone();
            cx.subscribe(&editor, move |_, event: &DocumentSaved, _| {
                saved.borrow_mut().push(event.0.clone());
            })
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("end", cx);
            window.input(" draft", cx);
            fs::remove_file(&path).unwrap();
            window.click("editor-save", cx);
            assert!(window.find("editor-error").visible());
            let tab = &editor.read(cx).tabs[0];
            assert_eq!(tab.buffer.read(cx).text(), "original draft");
            assert!(tab.dirty(cx));
            let error = tab.error.as_deref().unwrap();
            assert!(error.contains(relative.to_str().unwrap()));
            assert!(error.contains("moved or deleted"));
            assert!(error.contains("Restore the original file at this path"));
            assert!(!path.try_exists().unwrap());
        })
        .unwrap();
        cx.run_until_parked();
        assert!(saved.borrow().is_empty());

        fs::write(&path, "original").unwrap();
        cx.update_window(handle, |_, window, cx| {
            window.click("editor-save", cx);
            assert!(window.try_find("editor-error").is_none());
            assert!(!editor.read(cx).is_dirty(cx));
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(path).unwrap(), "original draft");
        assert_eq!(saved.borrow().as_slice(), &[relative]);
    }

    #[test]
    fn read_only_and_locked_files_offer_distinct_recovery() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("config.ini");
        let path = project.root.join(relative);
        fs::write(&path, "original").unwrap();
        let mut document = project.open_text(relative).unwrap();

        let permissions = fs::metadata(&path).unwrap().permissions();
        let mut read_only = permissions.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&path, read_only).unwrap();
        let denied = project.save_text(&mut document, "draft").unwrap_err();
        fs::set_permissions(&path, permissions).unwrap();
        let message = super::save_error_message(relative, &denied);
        assert!(message.contains("Write access was denied"));
        assert!(message.contains("Check the read-only setting and your write permissions"));

        let writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
        #[cfg(unix)]
        writer.try_lock().unwrap();
        let locked = project.save_text(&mut document, "draft").unwrap_err();
        let message = super::save_error_message(relative, &locked);
        assert!(message.contains("in use"));
        assert!(message.contains("Close it in the other program"));
        drop(writer);
        assert_eq!(fs::read_to_string(path).unwrap(), "original");
    }

    #[gpui_kit::test]
    fn composition_and_failed_save_keep_the_tab_and_emit_only_on_success(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("résumé.txt");
        let path = project.root.join(relative);
        fs::write(&path, "a\nb").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let saved = Rc::new(RefCell::new(Vec::new()));
        let _subscription = cx.update(|cx| {
            let saved = saved.clone();
            cx.subscribe(&editor, move |_, event: &DocumentSaved, _| {
                saved.borrow_mut().push(event.0.clone());
            })
        });
        let buffer = cx.read(|cx| editor.read(cx).tabs[0].buffer.clone());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            buffer.update(cx, |state, cx| {
                state.replace_text_in_range(Some(0..1), "café", window, cx)
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            buffer.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(Some(0..4), "a", None, window, cx);
            });
            assert!(editor.read(cx).is_dirty(cx));
            buffer.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "resume", None, window, cx);
            });
            window.click("editor-save", cx);
            assert!(
                editor.read(cx).tabs[0]
                    .error
                    .as_deref()
                    .unwrap()
                    .contains("text composition")
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), "a\nb");
            buffer.update(cx, |state, cx| {
                state.replace_text_in_range(None, "résumé", window, cx)
            });
            editor.update(cx, |editor, cx| {
                editor.open(project.open_text(relative).unwrap(), window, cx);
                assert_eq!(editor.tabs.len(), 1);
                assert_eq!(editor.tabs[0].buffer, buffer);
            });
            window.press("ctrl-w", cx);
            window.click("editor-cancel", cx);
            assert!(editor.read(cx).is_dirty(cx));
            fs::write(&path, "external edit").unwrap();
            window.press("ctrl-w", cx);
            window.click("editor-save-close", cx);
            assert_eq!(buffer.read(cx).text(), "résumé\nb");
            assert!(editor.read(cx).confirming.is_some());
            let error = editor.read(cx).tabs[0].error.as_deref().unwrap();
            assert!(error.contains("Save failed for “résumé.txt”"));
            assert!(error.contains("changed on disk"));
            assert!(error.contains("Copy your edits somewhere safe before closing"));
            assert!(error.contains("reopen the file and merge your changes"));
            assert_eq!(fs::read_to_string(&path).unwrap(), "external edit");
        })
        .unwrap();
        cx.run_until_parked();
        assert!(saved.borrow().is_empty());
        fs::write(&path, "a\nb").unwrap();
        cx.update_window(handle, |_, window, cx| {
            window.click("editor-save-close", cx)
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(path).unwrap(), "résumé\nb");
        assert_eq!(saved.borrow().as_slice(), &[relative.to_owned()]);
        assert!(!cx.read(|cx| editor.read(cx).has_tabs()));
    }

    #[test]
    fn batch_line_edit_applies_to_every_selection() {
        let (text, selections) = batch_line_edit(
            "a\nb\nc\nd",
            &[0..1, 4..5],
            &crate::editor::lines::move_down,
        )
        .expect("both lines move");
        assert_eq!(text, "b\na\nd\nc");
        assert_eq!(selections, [2..3, 6..7]);
    }

    #[gpui_kit::test]
    fn vertical_cursors_share_non_overlapping_line_commands(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("script.lua");
        fs::write(project.root.join(relative), "a\nb\nc\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let mut view = VisualTestContext::from_window(handle, cx);
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| {
            window.press("ctrl-alt-down", cx);
            window.press("ctrl-alt-down", cx);
        });
        cx.read(|cx| {
            let editor = editor.read(cx);
            assert!(editor.vertical_cursor.is_some(), "vice vertical action ran");
            assert_eq!(
                editor.tracked_selections,
                vec![0..0, 2..2, 4..4],
                "tracked selections"
            );
            assert_eq!(editor.tracked_active, Some(0..0), "tracked active");
        });
        view.update(|window, cx| window.press("ctrl-/", cx));
        cx.run_until_parked();
        assert_eq!(
            editor.read_with(cx, |editor, cx| editor.tabs[0]
                .buffer
                .read(cx)
                .text()
                .to_string()),
            "-- a\n-- b\n-- c\n"
        );
    }

    #[gpui_kit::test]
    fn line_commands_apply_to_tracked_cursors(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let relative = Path::new("notes.txt");
        fs::write(project.root.join(relative), "foo\nbar\nfoo\nbaz\n").unwrap();
        let (handle, editor) = open_editor(cx, &project, relative);
        let mut view = VisualTestContext::from_window(handle, cx);
        view.update(|window, cx| window.render_frame(cx));
        view.update(|window, cx| {
            window.press("ctrl-d", cx);
            window.press("ctrl-d", cx);
            window.press("alt-down", cx);
        });
        cx.run_until_parked();
        assert_eq!(
            editor.read_with(cx, |editor, cx| editor.tabs[0]
                .buffer
                .read(cx)
                .text()
                .to_string()),
            "bar\nfoo\nbaz\nfoo\n"
        );
        view.update(|window, cx| window.press("ctrl-z", cx));
        cx.run_until_parked();
        assert_eq!(
            editor.read_with(cx, |editor, cx| editor.tabs[0]
                .buffer
                .read(cx)
                .text()
                .to_string()),
            "foo\nbar\nfoo\nbaz\n"
        );
        cx.read(|cx| {
            let editor = editor.read(cx);
            assert_eq!(
                editor.tracked_selections,
                vec![0..3, 8..11],
                "undo restores the multi-cursor set"
            );
            assert_eq!(editor.tracked_active, Some(8..11));
        });
    }

    #[test]
    fn replace_all_ranges_are_not_capped() {
        let regex = regex::Regex::new("a").unwrap();
        let text = "a".repeat(MAX_SEARCH_MATCHES + 5);
        assert_eq!(
            ranges_from_regex_with_limit(&regex, &text, None).len(),
            MAX_SEARCH_MATCHES + 5
        );
        assert_eq!(
            ranges_from_regex_with_limit(&regex, &text, Some(10)).len(),
            10
        );
    }

    #[test]
    fn line_selection_rounds_multibyte_edges_to_a_char_boundary() {
        let text = "café\nnext";
        assert_eq!(select_line_range(text, &(0..5)), 0..6);
        assert_eq!(whole_lines(text, &(1..5)), 0..6);

        let emoji = "a🎉\n";
        assert_eq!(select_line_range(emoji, &(0..5)), 0..6);
        assert_eq!(whole_lines(emoji, &(1..5)), 0..6);
    }
}
