//! Line commands in the manner of Zed's editor: comment, move, duplicate, and delete
//! the lines a selection touches. They work on the buffer's LF text with UTF-8 byte
//! offsets and return one replacement, so each command is a single undo step.

use std::{ops::Range, path::Path};

/// Replace `range` with `text`, then select `selection` (offsets in the new text).
#[derive(Debug, PartialEq, Eq)]
pub struct LineEdit {
    pub range: Range<usize>,
    pub text: String,
    pub selection: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentStyle {
    /// A prefix on each line, such as `--` in Lua.
    Line(&'static str),
    /// Delimiters around the lines, such as `<!--` and `-->` in XML.
    Block(&'static str, &'static str),
}

/// The comment syntax for a file, by extension. JSON and plain text have none.
pub fn comment_style(path: &Path) -> Option<CommentStyle> {
    let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
    match extension.as_str() {
        "lua" => Some(CommentStyle::Line("--")),
        "toml" | "yaml" | "yml" => Some(CommentStyle::Line("#")),
        "ini" => Some(CommentStyle::Line(";")),
        "xml" | "meta" | "html" | "htm" => Some(CommentStyle::Block("<!--", "-->")),
        _ => None,
    }
}

/// The lines a selection touches, from the first line's start to the last line's end
/// (without its newline). A selection that ends at the start of a line leaves that line out.
fn block(text: &str, selection: &Range<usize>) -> Range<usize> {
    let start = text[..selection.start]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let mut end = selection.end;
    if selection.end > selection.start && end > start && text[..end].ends_with('\n') {
        end -= 1;
    }
    let end = text[end..]
        .find('\n')
        .map_or(text.len(), |index| end + index);
    start..end
}

fn shifted(selection: &Range<usize>, by: isize) -> Range<usize> {
    let move_by = |offset: usize| offset.saturating_add_signed(by);
    move_by(selection.start)..move_by(selection.end)
}

pub fn move_up(text: &str, selection: Range<usize>) -> Option<LineEdit> {
    let lines = block(text, &selection);
    if lines.start == 0 {
        return None;
    }
    let above = text[..lines.start - 1]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let previous = &text[above..lines.start - 1];
    Some(LineEdit {
        range: above..lines.end,
        text: format!("{}\n{previous}", &text[lines.clone()]),
        selection: shifted(&selection, -((previous.len() + 1) as isize)),
    })
}

pub fn move_down(text: &str, selection: Range<usize>) -> Option<LineEdit> {
    let lines = block(text, &selection);
    if lines.end + 1 >= text.len() {
        // There is no content line below; a trailing newline alone is not one.
        return None;
    }
    let below = text[lines.end + 1..]
        .find('\n')
        .map_or(text.len(), |index| lines.end + 1 + index);
    let next = &text[lines.end + 1..below];
    Some(LineEdit {
        range: lines.start..below,
        text: format!("{next}\n{}", &text[lines.clone()]),
        selection: shifted(&selection, (next.len() + 1) as isize),
    })
}

/// Copies the lines below themselves. The selection follows the copy.
pub fn duplicate(text: &str, selection: Range<usize>) -> LineEdit {
    let lines = block(text, &selection);
    let copy = &text[lines.clone()];
    LineEdit {
        range: lines.end..lines.end,
        text: format!("\n{copy}"),
        selection: shifted(&selection, (copy.len() + 1) as isize),
    }
}

/// Removes the lines and one line break, leaving the caret where they were.
pub fn delete(text: &str, selection: Range<usize>) -> LineEdit {
    let lines = block(text, &selection);
    let (range, caret) = if lines.end < text.len() {
        (lines.start..lines.end + 1, lines.start)
    } else if lines.start > 0 {
        let above = text[..lines.start - 1]
            .rfind('\n')
            .map_or(0, |index| index + 1);
        (lines.start - 1..lines.end, above)
    } else {
        (lines.clone(), 0)
    };
    LineEdit {
        range,
        text: String::new(),
        selection: caret..caret,
    }
}

/// Joins the selected lines, or the current line and the next one, with single
/// spaces. Leading and trailing whitespace on each line is dropped.
pub fn join(text: &str, selection: Range<usize>) -> Option<LineEdit> {
    let lines = block(text, &selection);
    let single = selection.is_empty() || !text[selection].contains('\n');
    if single && lines.end + 1 >= text.len() {
        // Nothing to join below the last content line.
        return None;
    }
    let end = if single && lines.end < text.len() {
        text[lines.end + 1..]
            .find('\n')
            .map_or(text.len(), |index| lines.end + 1 + index)
    } else {
        lines.end
    };
    let joined = text[lines.start..end]
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if joined.is_empty() {
        return None;
    }
    let caret = lines.start + joined.len();
    Some(LineEdit {
        range: lines.start..end,
        text: joined,
        selection: caret..caret,
    })
}

/// Comments the lines out, or back in when every non-blank line is already commented.
pub fn toggle_comment(
    text: &str,
    selection: Range<usize>,
    style: CommentStyle,
) -> Option<LineEdit> {
    let lines = block(text, &selection);
    let mut command_lines = lines.clone();
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    match style {
        CommentStyle::Line(prefix) => {
            let mut starts = Vec::new();
            let mut start = lines.start;
            for line in text[lines.clone()].split('\n') {
                if !line.trim().is_empty() {
                    starts.push((start, line.len() - line.trim_start().len(), line));
                }
                start += line.len() + 1;
            }
            if starts.is_empty() {
                return None;
            }
            let commented = starts
                .iter()
                .all(|(_, _, line)| line.trim_start().starts_with(prefix));
            if commented {
                for (start, indent, _) in &starts {
                    let at = start + indent;
                    let mut end = at + prefix.len();
                    if text[end..].starts_with(' ') {
                        end += 1;
                    }
                    edits.push((at..end, String::new()));
                }
            } else {
                let indent = starts
                    .iter()
                    .map(|(_, indent, _)| *indent)
                    .min()
                    .unwrap_or(0);
                for (start, _, _) in &starts {
                    let at = start + indent;
                    edits.push((at..at, format!("{prefix} ")));
                }
            }
        }
        CommentStyle::Block(open, close) => {
            // A caret inside the content does not include the marker lines in
            // `block`; pull in adjacent marker-only lines so unwrapping is
            // idempotent instead of nesting another pair.
            let previous_marker = command_lines.start.checked_sub(1).and_then(|end| {
                let start = text[..end].rfind('\n').map_or(0, |index| index + 1);
                (end > start && text[start..end].trim() == open).then_some((start, end + 1))
            });
            let next_marker = {
                let start = if text[command_lines.end..].starts_with('\n') {
                    command_lines.end + 1
                } else {
                    command_lines.end
                };
                if start < text.len() {
                    let end = text[start..]
                        .find('\n')
                        .map_or(text.len(), |index| start + index);
                    (text[start..end].trim() == close).then_some((start, end))
                } else {
                    None
                }
            };
            if let (Some(open_range), Some(close_range)) = (previous_marker, next_marker) {
                command_lines = open_range.0..close_range.1;
            }
            let body = &text[command_lines.clone()];
            let first = command_lines.start + (body.len() - body.trim_start().len());
            let last = command_lines.start + body.trim_end().len();
            if first >= last {
                return None;
            }
            let open_line_start = text[..first].rfind('\n').map_or(0, |index| index + 1);
            let open_line_end = text[first..].find('\n').map(|index| first + index);
            let close_line_start = text[..last].rfind('\n').map_or(0, |index| index + 1);
            // Markers on their own lines are removed together with those
            // lines, otherwise repeated toggles accumulate blank lines.
            let standalone = open_line_end.is_some_and(|end| {
                text[open_line_start..end].trim() == open
                    && close_line_start > end
                    && text[close_line_start..last].trim() == close
            });
            if standalone {
                edits.push((
                    open_line_start..open_line_end.expect("checked above") + 1,
                    String::new(),
                ));
                edits.push((close_line_start..last, String::new()));
            } else {
                let inner = &text[first..last];
                if inner.len() >= open.len() + close.len()
                    && inner.starts_with(open)
                    && inner.ends_with(close)
                {
                    let mut open_end = first + open.len();
                    let mut close_start = last - close.len();
                    if open_end < close_start && text[open_end..].starts_with(' ') {
                        open_end += 1;
                    }
                    if open_end < close_start && text[..close_start].ends_with(' ') {
                        close_start -= 1;
                    }
                    edits.push((first..open_end, String::new()));
                    edits.push((close_start..last, String::new()));
                } else {
                    edits.push((first..first, format!("{open} ")));
                    edits.push((last..last, format!(" {close}")));
                }
            }
        }
    }
    Some(apply(text, command_lines, &edits, &selection))
}

/// Joins edits made inside `lines` into one replacement and moves the selection with them.
fn apply(
    text: &str,
    lines: Range<usize>,
    edits: &[(Range<usize>, String)],
    selection: &Range<usize>,
) -> LineEdit {
    let mut replaced = String::new();
    let mut at = lines.start;
    for (range, insert) in edits {
        replaced.push_str(&text[at..range.start]);
        replaced.push_str(insert);
        at = range.end;
    }
    replaced.push_str(&text[at..lines.end]);
    let map = |offset: usize| {
        let mut moved = offset as isize;
        for (range, insert) in edits {
            if range.end <= offset {
                moved += insert.len() as isize - range.len() as isize;
            } else if range.start < offset {
                // Inside removed text: land where it started.
                moved -= (offset - range.start) as isize;
                break;
            } else {
                break;
            }
        }
        moved.max(0) as usize
    };
    LineEdit {
        range: lines,
        text: replaced,
        selection: map(selection.start)..map(selection.end),
    }
}

/// Parses `120` or `120:8` (1-based) for Go to Line.
pub fn parse_line_target(text: &str) -> Option<(usize, usize)> {
    let text = text.trim();
    let (line, column) = match text.split_once([':', ',']) {
        Some((line, column)) => (line.trim(), Some(column.trim())),
        None => (text, None),
    };
    let line = line.parse::<usize>().ok().filter(|line| *line > 0)?;
    let column = match column {
        Some(column) => column.parse::<usize>().ok().filter(|column| *column > 0)?,
        None => 1,
    };
    Some((line, column))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies an edit and renders the selection as `[` and `]`, or `|` for a caret.
    fn run(text: &str, edit: LineEdit) -> String {
        let mut out = text.to_owned();
        out.replace_range(edit.range, &edit.text);
        let (start, end) = (edit.selection.start, edit.selection.end);
        if start == end {
            out.insert(start, '|');
        } else {
            out.insert(end, ']');
            out.insert(start, '[');
        }
        out
    }

    /// Splits `a|b` or `a[b]c` into text and selection.
    fn at(marked: &str) -> (String, Range<usize>) {
        if let Some(caret) = marked.find('|') {
            return (marked.replacen('|', "", 1), caret..caret);
        }
        let start = marked.find('[').unwrap();
        let end = marked.find(']').unwrap() - 1;
        (marked.replacen(['[', ']'], "", 2), start..end)
    }

    fn check(
        marked: &str,
        command: impl Fn(&str, Range<usize>) -> Option<LineEdit>,
    ) -> Option<String> {
        let (text, selection) = at(marked);
        command(&text, selection).map(|edit| run(&text, edit))
    }

    #[test]
    fn lines_move_up_and_down_with_the_selection() {
        assert_eq!(check("a\nb|b\nc", move_up).as_deref(), Some("b|b\na\nc"));
        assert_eq!(check("a\nb|b\nc", move_down).as_deref(), Some("a\nc\nb|b"));
        assert_eq!(check("a|\nb", move_up), None);
        assert_eq!(check("a\nb|", move_down), None);
        assert_eq!(check("a\nb|\n", move_down), None);
        // A selection over two lines moves both; one ending at a line start excludes that line.
        assert_eq!(
            check("x\n[a\nb]\ny", move_up).as_deref(),
            Some("[a\nb]\nx\ny")
        );
        assert_eq!(check("[a\n]b\nc", move_down).as_deref(), Some("b\n[a\n]c"));
        assert_eq!(check("一\n二|", move_up).as_deref(), Some("二|\n一"));
    }

    #[test]
    fn lines_duplicate_below_and_delete_with_their_break() {
        assert_eq!(
            check("a\nb|c\nd", |t, s| Some(duplicate(t, s))).as_deref(),
            Some("a\nbc\nb|c\nd")
        );
        assert_eq!(
            check("a\nb|c\nd", |t, s| Some(delete(t, s))).as_deref(),
            Some("a\n|d")
        );
        assert_eq!(
            check("a\nb|c", |t, s| Some(delete(t, s))).as_deref(),
            Some("|a")
        );
        assert_eq!(
            check("on|ly", |t, s| Some(delete(t, s))).as_deref(),
            Some("|")
        );
    }

    #[test]
    fn line_comments_toggle_at_the_shared_indent_and_skip_blank_lines() {
        let lua = |t: &str, s| toggle_comment(t, s, CommentStyle::Line("--"));
        assert_eq!(
            check("  [local a = 1\n\n    b()]\n", lua).as_deref(),
            Some("  -- [local a = 1\n\n  --   b()]\n")
        );
        assert_eq!(
            check("  -- local a|\n  --b()", |t, s| {
                toggle_comment(t, s, CommentStyle::Line("--"))
            })
            .as_deref(),
            Some("  local a|\n  --b()")
        );
        assert_eq!(
            check("x = 1|", |t, s| toggle_comment(
                t,
                s,
                CommentStyle::Line("#")
            ))
            .as_deref(),
            Some("# x = 1|")
        );
        assert_eq!(
            check("|\n", |t, s| toggle_comment(t, s, CommentStyle::Line("#"))),
            None
        );
    }

    #[test]
    fn joined_lines_trim_indentation_and_keep_the_caret() {
        assert_eq!(check("a|\nb\nc", join).as_deref(), Some("a b|\nc"));
        assert_eq!(check("[a\nb]\nc", join).as_deref(), Some("a b|\nc"));
        assert_eq!(check("a\n[ b\n c]\nd", join).as_deref(), Some("a\nb c|\nd"));
        assert_eq!(check("  x|\n", join), None);
    }

    #[test]
    fn block_comments_wrap_and_unwrap_the_trimmed_lines() {
        let xml = |t: &str, s| toggle_comment(t, s, CommentStyle::Block("<!--", "-->"));
        assert_eq!(
            check("  <Item>|</Item>", xml).as_deref(),
            Some("  <!-- <Item>|</Item> -->")
        );
        assert_eq!(
            check("  <!-- <Item>|</Item> -->", xml).as_deref(),
            Some("  <Item>|</Item>")
        );
        assert_eq!(
            check("<!--\n  <Item>|\n-->", xml).as_deref(),
            Some("  <Item>|\n")
        );
    }

    #[test]
    fn comment_styles_follow_the_extension_and_targets_parse() {
        assert_eq!(
            comment_style(Path::new("a.LUA")),
            Some(CommentStyle::Line("--"))
        );
        assert_eq!(
            comment_style(Path::new("handling.meta")),
            Some(CommentStyle::Block("<!--", "-->"))
        );
        assert_eq!(comment_style(Path::new("config.json")), None);
        assert_eq!(parse_line_target("120"), Some((120, 1)));
        assert_eq!(parse_line_target(" 120:8 "), Some((120, 8)));
        assert_eq!(parse_line_target("0"), None);
        assert_eq!(parse_line_target("12:"), None);
        assert_eq!(parse_line_target("x"), None);
    }
}
