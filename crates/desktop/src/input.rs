// Adapted from Zed GPUI examples/input.rs (Apache-2.0). See docs/licenses/GPUI-APACHE-2.0.
use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ShapedLine, SharedString, Style,
    TextRun, UTF16Selection, Window, actions, div, fill, point, prelude::*, px, relative, rgb,
    size,
};
use kitweft_core::rope::Rope;
use kitweft_core::syntax;
use unicode_segmentation::*;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectAll,
        Home,
        End,
        Newline,
        Undo,
        Redo,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
        SelectOccurrences,
    ]
);

pub struct TextInput {
    focus_handle: FocusHandle,
    context: &'static str,
    label: &'static str,
    language: Language,
    content: SharedString,
    rope: Rope,
    external_syntax: Option<Vec<syntax::Span>>,
    reveal: bool,
    scroll: Point<Pixels>,
    selected_range: Range<usize>,
    extra_selections: Vec<Range<usize>>,
    edit_feedback: Option<&'static str>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    undo_stack: Vec<(Rope, Range<usize>)>,
    redo_stack: Vec<(Rope, Range<usize>)>,
    last_layout: Option<Vec<Row>>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
}

fn shared_range(old: &str, new: &str, range: &Range<usize>) -> Range<usize> {
    let prefix = old.floor_char_boundary(
        old.bytes()
            .zip(new.bytes())
            .take_while(|(a, b)| a == b)
            .count(),
    );
    let suffix = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let map = |offset: usize| {
        if offset < prefix {
            offset
        } else if offset >= old.len() - suffix {
            new.len() - (old.len() - offset)
        } else {
            new.floor_char_boundary(offset.min(new.len() - suffix))
        }
    };
    map(range.start)..map(range.end)
}

impl TextInput {
    pub fn new(cx: &mut Context<Self>, label: &'static str) -> Self {
        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            context: "TextInput",
            label,
            language: Language::Plain,
            content: "".into(),
            rope: Rope::new(""),
            external_syntax: None,
            reveal: true,
            scroll: Point::default(),
            selected_range: 0..0,
            extra_selections: Vec::new(),
            edit_feedback: None,
            selection_reversed: false,
            marked_range: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
        }
    }

    pub fn palette(cx: &mut Context<Self>) -> Self {
        Self {
            context: "ToolSearch",
            ..Self::new(cx, "Commands")
        }
    }

    fn gutter(&self) -> f32 {
        if self.context == "CodeEditor" {
            GUTTER
        } else {
            8.
        }
    }

    pub fn command(cx: &mut Context<Self>, label: &'static str) -> Self {
        Self {
            context: "ShellInput",
            ..Self::new(cx, label)
        }
    }

    pub fn set(&mut self, text: String, cx: &mut Context<Self>) {
        self.rope = Rope::new(&text);
        self.external_syntax = None;
        self.content = text.into();
        self.selected_range = 0..0;
        self.extra_selections.clear();
        self.edit_feedback = None;
        self.selection_reversed = false;
        self.marked_range = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_layout = None;
        self.last_bounds = None;
        self.scroll = Point::default();
        self.reveal = true;
        cx.notify();
    }

    pub fn value(&self) -> &str {
        &self.content
    }
    pub(super) fn sync_shared(&mut self, text: String, cx: &mut Context<Self>) {
        if self.is_composing() || self.value() == text {
            return;
        }
        let range = shared_range(self.value(), &text, &self.selected_range);
        let reversed = self.selection_reversed;
        let scroll = self.scroll;
        // Undo snapshots refer to the previous shared base and could erase a peer's edits.
        self.set(text, cx);
        self.selected_range = range;
        self.selection_reversed = reversed;
        self.scroll = scroll;
    }
    #[cfg(all(test, feature = "window-test"))]
    #[allow(dead_code)]
    pub(super) fn has_external_colors(&self) -> bool {
        self.external_syntax
            .as_ref()
            .is_some_and(|spans| spans.windows(2).any(|pair| pair[0].color != pair[1].color))
    }

    pub fn apply_external_syntax(
        &mut self,
        expected: &str,
        spans: Vec<syntax::Span>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.value() != expected || self.is_composing() {
            return false;
        }
        self.external_syntax = Some(spans);
        cx.notify();
        true
    }

    pub fn edit_feedback(&self) -> Option<&'static str> {
        self.edit_feedback
    }

    pub fn set_language(&mut self, extension: &str, cx: &mut Context<Self>) {
        self.context = "CodeEditor";
        self.language = Language::from_extension(extension);
        cx.notify();
    }

    /// Select the next match after the current selection, wrapping once.
    pub fn find(
        &mut self,
        query: &str,
        backward: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(range) = find_match(&self.content, query, &self.selected_range, backward) else {
            return false;
        };
        self.selected_range = range;
        self.extra_selections.clear();
        self.selection_reversed = backward;
        self.reveal = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
        true
    }

    pub fn select_match(
        &mut self,
        range: Range<usize>,
        query: &str,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.is_composing() || query.is_empty() || self.content.get(range.clone()) != Some(query)
        {
            return false;
        }
        self.select_location(range, w, cx)
    }

    pub(super) fn select_location(
        &mut self,
        range: Range<usize>,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.is_composing() || self.content.get(range.clone()).is_none() {
            return false;
        }
        self.selected_range = range;
        self.extra_selections.clear();
        self.selection_reversed = false;
        self.reveal = true;
        w.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
        true
    }

    pub fn is_composing(&self) -> bool {
        self.marked_range.is_some()
    }

    fn select_occurrences(
        &mut self,
        _: &SelectOccurrences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.context != "CodeEditor" || self.is_composing() || self.selected_range.is_empty() {
            return;
        }
        let Some(needle) = self.content.get(self.selected_range.clone()) else {
            return;
        };
        if needle.contains(['\n', '\r']) {
            return;
        }
        let ranges = self
            .content
            .match_indices(needle)
            .take(501)
            .map(|(i, _)| i..i + needle.len())
            .collect::<Vec<_>>();
        if ranges.len() > 500 || ranges.len() < 2 || !ranges.contains(&self.selected_range) {
            return;
        }
        self.extra_selections = ranges
            .into_iter()
            .filter(|r| *r != self.selected_range)
            .collect();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn position(&self) -> (usize, usize) {
        let before = &self.content[..self.cursor_offset()];
        let line = before.bytes().filter(|&byte| byte == b'\n').count() + 1;
        let column = before
            .rsplit('\n')
            .next()
            .unwrap_or("")
            .graphemes(true)
            .count()
            + 1;
        (line, column)
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, false, window, cx);
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, false, window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, true, window, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, true, window, cx);
    }

    fn move_vertical(
        &mut self,
        direction: isize,
        select: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let (line, column) = self.position();
        let target = (line as isize + direction).max(1) as usize;
        let offset = line_start(&self.content, target)
            .map(|start| {
                let end = line_end(&self.content, start);
                self.content[start..end]
                    .grapheme_indices(true)
                    .nth(column.saturating_sub(1))
                    .map(|(relative, _)| start + relative)
                    .unwrap_or(end)
            })
            .unwrap_or(self.content.len());
        if select {
            self.select_to(offset, window, cx)
        } else {
            self.move_to(offset, window, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.content[..self.cursor_offset()]
            .rfind('\n')
            .map_or(0, |i| i + 1);
        self.move_to(start, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let end = line_end(&self.content, self.cursor_offset());
        self.move_to(end, window, cx);
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        self.replace_text_in_range(None, "\n", window, cx);
    }

    #[cfg(all(test, feature = "window-test"))]
    #[allow(dead_code)]
    pub fn check_composition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.content.clone();
        self.backspace(&Backspace, window, cx);
        self.delete(&Delete, window, cx);
        self.cut(&Cut, window, cx);
        self.paste(&Paste, window, cx);
        self.revert("different", window, cx);
        assert_eq!(self.content, before);
        assert!(self.is_composing());
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if !self.extra_selections.is_empty() && self.selected_range.is_empty() {
            let mut ranges = self
                .extra_selections
                .iter()
                .chain(std::iter::once(&self.selected_range))
                .map(|r| self.previous_boundary(r.start)..r.start)
                .collect::<Vec<_>>();
            ranges.sort_by_key(|r| r.start);
            self.apply_multi(ranges, "", window, cx);
            return;
        }
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                window.play_system_bell();
                return;
            }
            self.select_to(prev, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if !self.extra_selections.is_empty() && self.selected_range.is_empty() {
            let mut ranges = self
                .extra_selections
                .iter()
                .chain(std::iter::once(&self.selected_range))
                .map(|r| r.start..self.next_boundary(r.start))
                .collect::<Vec<_>>();
            ranges.sort_by_key(|r| r.start);
            self.apply_multi(ranges, "", window, cx);
            return;
        }
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                window.play_system_bell();
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_selecting = true;
        window.request_virtual_keyboard();

        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), window, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    pub fn revert(&mut self, saved: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() || saved == self.value() {
            return;
        }
        self.remember();
        self.rope = Rope::new(saved);
        self.external_syntax = None;
        self.content = saved.to_owned().into();
        self.last_layout = None;
        self.move_to(0, window, cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn remember(&mut self) {
        push_snapshot(&mut self.undo_stack, &self.rope, &self.selected_range);
        self.redo_stack.clear();
    }

    fn apply_multi(
        &mut self,
        mut ranges: Vec<Range<usize>>,
        text: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        ranges.sort_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for range in ranges {
            if let Some(last) = merged.last_mut()
                && (range.start < last.end || range == *last)
            {
                last.end = last.end.max(range.end);
            } else {
                merged.push(range);
            }
        }
        let ranges = merged;
        let Some(updated) = kitweft_core::document::splice_many(&self.content, &ranges, text)
        else {
            self.edit_feedback =
                Some("Multi-edit refused · overlapping selections or result exceeds 16 MiB");
            cx.notify();
            return;
        };
        self.edit_feedback = None;
        let primary = self.selected_range.clone();
        let mut delta = 0isize;
        let mut carets = Vec::new();
        for range in &ranges {
            let position = (range.start as isize + delta) as usize + text.len();
            carets.push((range.clone(), position..position));
            delta += text.len() as isize - range.len() as isize;
        }
        let mut next_rope = self.rope.clone();
        for range in ranges.iter().rev() {
            let Some(next) = next_rope.splice(range.clone(), text) else {
                return;
            };
            next_rope = next;
        }
        self.remember();
        self.rope = next_rope;
        self.external_syntax = None;
        self.content = updated.into();
        self.selected_range = carets
            .iter()
            .find(|(r, _)| {
                if primary.is_empty() {
                    r.end == primary.start || r.start == primary.start
                } else {
                    r == &primary
                }
            })
            .map(|(_, c)| c.clone())
            .unwrap_or_else(|| carets[0].1.clone());
        self.extra_selections = carets
            .into_iter()
            .map(|(_, c)| c)
            .filter(|c| *c != self.selected_range)
            .collect();
        self.extra_selections.dedup();
        self.last_layout = None;
        self.reveal = true;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn undo_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if let Some((text, selection)) = self.undo_stack.pop() {
            push_snapshot(&mut self.redo_stack, &self.rope, &self.selected_range);
            self.rope = text;
            self.external_syntax = None;
            self.content = self.rope.to_text().into();
            self.last_layout = None;
            self.selected_range = selection;
            self.extra_selections.clear();
            self.selection_reversed = false;
            self.marked_range = None;
            self.reveal = true;
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    pub fn redo_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if let Some((text, selection)) = self.redo_stack.pop() {
            push_snapshot(&mut self.undo_stack, &self.rope, &self.selected_range);
            self.rope = text;
            self.external_syntax = None;
            self.content = self.rope.to_text().into();
            self.last_layout = None;
            self.selected_range = selection;
            self.extra_selections.clear();
            self.selection_reversed = false;
            self.marked_range = None;
            self.reveal = true;
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        self.undo_edit(window, cx);
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        self.redo_edit(window, cx);
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.extra_selections.clear();
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.reveal = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    pub(super) fn single_range(&self) -> Option<Range<usize>> {
        (!self.is_composing() && self.extra_selections.is_empty())
            .then(|| self.selected_range.clone())
    }
    pub(super) fn replace_reviewed(
        &mut self,
        range: &Range<usize>,
        replacement: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.single_range().as_ref() != Some(range) {
            return false;
        }
        self.replace_text_in_range(Some(self.range_to_utf16(range)), replacement, w, cx);
        true
    }
    pub(super) fn complete(
        &mut self,
        item: &kitweft_core::lsp::Suggestion,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.is_composing()
            || !self.extra_selections.is_empty()
            || !self.selected_range.is_empty()
            || self.cursor_offset() != item.range.end
            || !self
                .content
                .get(item.range.clone())
                .is_some_and(|prefix| item.insert.starts_with(prefix))
        {
            return false;
        }
        self.replace_text_in_range(Some(self.range_to_utf16(&item.range)), &item.insert, w, cx);
        true
    }
    pub(super) fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        let Some(rows) = &self.last_layout else {
            return self.cursor_offset();
        };
        let Some(row) = rows
            .iter()
            .find(|r| position.y < r.top + px(HEIGHT))
            .or_else(|| rows.last())
        else {
            return 0;
        };
        (row.bytes.start + row.line.closest_index_for_x(position.x - row.left))
            .min(self.content.len())
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.extra_selections.clear();
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.reveal = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;

        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }

        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;

        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }

        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

const HISTORY_BYTES: usize = 16 * 1024 * 1024;

fn push_snapshot(history: &mut Vec<(Rope, Range<usize>)>, text: &Rope, selection: &Range<usize>) {
    // Keep one undo step even if the current document exceeds the history budget.
    let mut total = text.len();
    let keep = history
        .iter()
        .rev()
        .take(99)
        .take_while(|(previous, _)| {
            total += previous.len();
            total <= HISTORY_BYTES
        })
        .count();
    history.drain(..history.len() - keep);
    history.push((text.clone(), selection.clone()));
}

#[cfg(test)]
mod history_tests {
    #[test]
    fn bounded_by_bytes_and_count() {
        use super::{HISTORY_BYTES, Rope, push_snapshot};
        let mut history = Vec::new();
        for _ in 0..200 {
            push_snapshot(&mut history, &Rope::new(&"x".repeat(1024 * 1024)), &(0..0));
        }
        assert_eq!(
            history.iter().map(|(s, _)| s.len()).sum::<usize>(),
            HISTORY_BYTES
        );
        for _ in 0..200 {
            push_snapshot(&mut history, &Rope::new("small"), &(0..0));
        }
        assert_eq!(history.len(), 100);
    }
}

fn line_start(text: &str, line: usize) -> Option<usize> {
    if line == 1 {
        return Some(0);
    }
    text.match_indices('\n')
        .nth(line - 2)
        .map(|(index, _)| index + 1)
}

fn line_end(text: &str, start: usize) -> usize {
    let end = text[start..]
        .find('\n')
        .map_or(text.len(), |index| start + index);
    if end > start && text.as_bytes()[end - 1] == b'\r' {
        end - 1
    } else {
        end
    }
}

fn normalize_newlines(source: &str, inserted: &str) -> String {
    if !inserted.contains(['\r', '\n']) {
        return inserted.to_owned();
    }
    let crlf = source
        .split_once('\n')
        .is_some_and(|(first, _)| first.ends_with('\r'));
    let newline = if crlf { "\r\n" } else { "\n" };
    inserted
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', newline)
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.extra_selections.clear();
        self.selection_reversed = false;
        self.reveal = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        let new_text = normalize_newlines(&self.content, new_text);
        if range_utf16.is_none()
            && self.marked_range.is_none()
            && !self.extra_selections.is_empty()
            && range == self.selected_range
        {
            let mut ranges = self.extra_selections.clone();
            ranges.push(self.selected_range.clone());
            self.apply_multi(ranges, &new_text, window, cx);
            return;
        }
        if !self.extra_selections.is_empty() {
            self.edit_feedback = Some("Finish multi-edit before using text composition");
            cx.notify();
            return;
        }
        let Some(updated) = kitweft_core::document::splice(&self.content, range.clone(), &new_text)
        else {
            return;
        };
        let Some(next_rope) = self.rope.splice(range.clone(), &new_text) else {
            return;
        };
        if self.marked_range.is_none() {
            self.remember();
        }
        self.last_layout = None;
        self.rope = next_rope;
        self.external_syntax = None;
        self.content = updated.into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range.take();
        self.reveal = true;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.extra_selections.is_empty() {
            self.edit_feedback = Some("Finish multi-edit before using text composition");
            cx.notify();
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        let new_text = normalize_newlines(&self.content, new_text);
        let Some(updated) = kitweft_core::document::splice(&self.content, range.clone(), &new_text)
        else {
            return;
        };
        let Some(next_rope) = self.rope.splice(range.clone(), &new_text) else {
            return;
        };
        if self.marked_range.is_none() {
            self.remember();
        }
        self.last_layout = None;
        self.rope = next_rope;
        self.external_syntax = None;
        self.content = updated.into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        self.reveal = true;

        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let row = self
            .last_layout
            .as_ref()?
            .iter()
            .find(|r| r.bytes.contains(&range.start) || r.bytes.end == range.start)?;
        Some(Bounds::from_corners(
            point(row.x(range.start), row.top),
            point(
                row.x(range.end).max(row.x(range.start) + px(1.)),
                row.top + px(HEIGHT),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.last_bounds?.localize(&point)?;
        Some(self.offset_to_utf16(self.index_for_mouse_position(point)))
    }
}

const HEIGHT: f32 = 24.;
const GUTTER: f32 = 68.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Language {
    Plain,
    Rust,
    Python,
    Javascript,
    Markdown,
}

impl Language {
    fn from_extension(extension: &str) -> Self {
        match extension {
            "rs" => Self::Rust,
            "py" => Self::Python,
            "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" => Self::Javascript,
            "md" | "markdown" => Self::Markdown,
            _ => Self::Plain,
        }
    }
}

fn find_match(
    text: &str,
    query: &str,
    selection: &Range<usize>,
    backward: bool,
) -> Option<Range<usize>> {
    if query.is_empty() {
        return None;
    }
    let position = if backward {
        text[..selection.start]
            .rfind(query)
            .or_else(|| text.rfind(query))?
    } else {
        text[selection.end..]
            .find(query)
            .map(|offset| selection.end + offset)
            .or_else(|| text.find(query))?
    };
    Some(position..position + query.len())
}

// Run lengths stay on UTF-8 boundaries so GPUI receives the original byte counts.
fn syntax_runs(text: &str, language: Language) -> Vec<(usize, u32)> {
    const NORMAL: u32 = 0xd9e1eb;
    const KEYWORD: u32 = 0xb3a5f4;
    const STRING: u32 = 0xa9d984;
    const COMMENT: u32 = 0x8295a4;
    const NUMBER: u32 = 0xe6be82;
    if text.is_empty() {
        return vec![(0, NORMAL)];
    }
    if language == Language::Markdown {
        let color = if text.starts_with('#') {
            KEYWORD
        } else if text.starts_with('>') {
            COMMENT
        } else {
            NORMAL
        };
        return vec![(text.len(), color)];
    }
    if language == Language::Plain {
        return vec![(text.len(), NORMAL)];
    }
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        let color;
        if (language == Language::Python && bytes[at] == b'#')
            || (language != Language::Python && bytes[at..].starts_with(b"//"))
        {
            at = bytes.len();
            color = COMMENT;
        } else if bytes[at] == b'"'
            || bytes[at] == b'\''
            || (language == Language::Javascript && bytes[at] == b'`')
        {
            let quote = bytes[at];
            at += 1;
            while at < bytes.len() {
                if bytes[at] == b'\\' {
                    at += 1;
                    if at < bytes.len() {
                        at += text[at..].chars().next().unwrap().len_utf8();
                    }
                } else if bytes[at] == quote {
                    at += 1;
                    break;
                } else {
                    at += 1;
                }
            }
            color = STRING;
        } else if bytes[at].is_ascii_digit() {
            at += 1;
            while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                at += 1;
            }
            color = NUMBER;
        } else if bytes[at].is_ascii_alphabetic() || bytes[at] == b'_' {
            at += 1;
            while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                at += 1;
            }
            color = if is_keyword(&text[start..at], language) {
                KEYWORD
            } else {
                NORMAL
            };
        } else {
            at += text[at..].chars().next().unwrap().len_utf8();
            color = NORMAL;
        }
        if let Some((length, previous)) = spans.last_mut()
            && *previous == color
        {
            *length += at - start;
        } else {
            spans.push((at - start, color));
        }
    }
    spans
}

fn is_keyword(word: &str, language: Language) -> bool {
    let words: &[&str] = match language {
        Language::Rust => &[
            "fn", "let", "mut", "pub", "impl", "struct", "enum", "trait", "use", "mod", "if",
            "else", "match", "for", "while", "loop", "return", "async", "await", "const", "static",
            "self", "Self",
        ],
        Language::Python => &[
            "def", "class", "import", "from", "as", "if", "elif", "else", "for", "while", "return",
            "async", "await", "with", "try", "except", "raise", "True", "False", "None",
        ],
        Language::Javascript => &[
            "function",
            "const",
            "let",
            "var",
            "class",
            "interface",
            "type",
            "export",
            "import",
            "from",
            "if",
            "else",
            "for",
            "while",
            "return",
            "async",
            "await",
            "new",
            "true",
            "false",
            "null",
        ],
        _ => &[],
    };
    words.contains(&word)
}

#[cfg(test)]
mod syntax_tests {

    #[test]
    fn shared_selection_follows_remote_insertions_and_stays_on_utf8_boundaries() {
        let old = "a한글🦀";
        let new = "추가\na한글🦀";
        let selection = super::shared_range(old, new, &(1..7));
        assert_eq!(&new[selection], "한글");
        assert_eq!(super::shared_range(old, "a🦀", &(4..7)), 1..1);
        assert_eq!(super::shared_range(old, "a한글🦀!", &(1..7)), 1..7);
    }

    #[test]
    fn ranges_cover_utf8_text_and_respect_strings() {
        use super::{Language, syntax_runs};
        for (text, language) in [
            ("let 한글 = \"// literal\"; // note", Language::Rust),
            ("def 함수(): # comment", Language::Python),
            ("const 🦀 = `// literal`;", Language::Javascript),
            ("let s = \"\\한글\";", Language::Rust),
            ("# 제목 🦀", Language::Markdown),
        ] {
            let runs = syntax_runs(text, language);
            assert_eq!(runs.iter().map(|(len, _)| len).sum::<usize>(), text.len());
            assert!(runs.iter().all(|(len, _)| *len > 0));
        }
        assert_eq!(
            syntax_runs("// literal", Language::Plain),
            vec![(10, 0xd9e1eb)]
        );
        assert_ne!(syntax_runs("let value = 12", Language::Rust)[0].1, 0xd9e1eb);
    }

    #[test]
    fn search_wraps_and_keeps_utf8_boundaries() {
        use super::find_match;
        let text = "한글🦀 한글🦀";
        let first = find_match(text, "🦀", &(0..0), false).unwrap();
        let second = find_match(text, "🦀", &first, false).unwrap();
        assert_eq!(&text[second.clone()], "🦀");
        assert_eq!(find_match(text, "🦀", &second, false), Some(first.clone()));
        assert_eq!(find_match(text, "🦀", &first, true), Some(second));
        assert_eq!(find_match(text, "", &(0..0), false), None);
    }

    #[test]
    fn extension_mapping_covers_requested_languages() {
        use super::Language;
        for (extension, expected) in [
            ("rs", Language::Rust),
            ("py", Language::Python),
            ("tsx", Language::Javascript),
            ("md", Language::Markdown),
            ("txt", Language::Plain),
        ] {
            assert_eq!(Language::from_extension(extension), expected);
        }
    }
}

#[derive(Clone)]
struct Row {
    bytes: Range<usize>,
    line: ShapedLine,
    number: Option<ShapedLine>,
    top: Pixels,
    left: Pixels,
}

impl Row {
    fn x(&self, byte: usize) -> Pixels {
        self.left
            + self
                .line
                .x_for_index(byte.clamp(self.bytes.start, self.bytes.end) - self.bytes.start)
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.input.update(cx, |input, _| {
            let h = px(HEIGHT);
            let gutter = input.gutter();
            let (row, _) = input.position();
            let caret_y = h * ((row - 1) as f32);
            let bottom = (bounds.size.height - h).max(px(0.));
            if input.reveal {
                input.scroll.y = input.scroll.y.clamp(caret_y - bottom, caret_y);
            }
            let count = input.content.matches('\n').count() + 1;
            input.scroll.y = input
                .scroll
                .y
                .clamp(px(0.), (h * count as f32 - bounds.size.height).max(px(0.)));
            let start = (input.scroll.y / h).floor() as usize;
            let visible = (bounds.size.height / h).ceil() as usize + 1;
            let mut rows = Vec::new();
            let style = window.text_style();
            let shape = |text: SharedString, spans: Vec<(usize, u32)>, sz: f32| {
                let runs = spans
                    .into_iter()
                    .map(|(len, color)| TextRun {
                        len,
                        font: style.font(),
                        color: rgb(color).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    })
                    .collect::<Vec<_>>();
                window.text_system().shape_line(text, px(sz), &runs, None)
            };
            let mut offset = 0;
            for (i, raw) in input.content.split('\n').enumerate().take(start + visible) {
                let base = offset;
                offset += raw.len() + 1;
                if i < start {
                    continue;
                }
                let text = raw.strip_suffix('\r').unwrap_or(raw);
                let bytes = base..base + text.len();
                let language = if matches!(input.context, "TextInput" | "CodeEditor") {
                    input.language
                } else {
                    Language::Plain
                };
                let runs = input
                    .external_syntax
                    .as_ref()
                    .map(|spans| syntax::runs_for_line(spans, bytes.clone()))
                    .unwrap_or_else(|| syntax_runs(text, language));
                let line = shape(text.to_owned().into(), runs, 14.);
                if input.reveal && row == i + 1 {
                    let caret = line
                        .x_for_index(input.cursor_offset().saturating_sub(base).min(text.len()));
                    let available = (bounds.size.width - px(gutter + 12.)).max(px(0.));
                    input.scroll.x = input.scroll.x.clamp(caret - available, caret);
                }
                rows.push(Row {
                    bytes,
                    line,
                    number: (input.context == "CodeEditor").then(|| {
                        shape(
                            (i + 1).to_string().into(),
                            vec![(
                                (i + 1).to_string().len(),
                                if row == i + 1 { 0x70e4c1 } else { 0x8692a3 },
                            )],
                            12.,
                        )
                    }),
                    top: bounds.top() + h * i as f32 - input.scroll.y,
                    left: px(0.),
                });
            }
            let width = rows
                .iter()
                .map(|r| r.line.width())
                .max()
                .unwrap_or_default();
            input.scroll.x = input.scroll.x.clamp(
                px(0.),
                (width + px(gutter + 12.) - bounds.size.width).max(px(0.)),
            );
            for r in &mut rows {
                r.left = bounds.left() + px(gutter) - input.scroll.x;
            }
            input.reveal = false;
            input.last_layout = Some(rows);
            input.last_bounds = Some(bounds);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        let input = self.input.read(cx);
        let selection = input.selected_range.clone();
        let mut selections = input.extra_selections.clone();
        selections.push(selection.clone());
        let marked = input.marked_range.clone();
        let caret = input.cursor_offset();
        let rows = input.last_layout.clone().unwrap_or_default();
        let gutter = input.gutter();
        let h = px(HEIGHT);
        for row in rows {
            let current = (row.bytes.start..=row.bytes.end).contains(&caret);
            if current {
                window.paint_quad(fill(
                    Bounds::new(point(bounds.left(), row.top), size(bounds.size.width, h)),
                    rgb(0x192a2e),
                ));
            }
            if let Some(number) = &row.number {
                let origin = point(bounds.left() + px(gutter - 18.) - number.width(), row.top);
                let _ = number.paint(origin, h, gpui::TextAlign::Left, None, window, cx);
            }
            let mask = Bounds::new(
                point(bounds.left() + px(gutter), bounds.top()),
                size(
                    (bounds.size.width - px(gutter)).max(px(0.)),
                    bounds.size.height,
                ),
            );
            window.with_content_mask(Some(gpui::ContentMask { bounds: mask }), |w| {
                for selection in &selections {
                    if !selection.is_empty()
                        && selection.start <= row.bytes.end
                        && selection.end > row.bytes.start
                    {
                        let x = row.x(selection.start);
                        let end = row.x(selection.end)
                            + if selection.end > row.bytes.end {
                                px(7.)
                            } else {
                                px(0.)
                            };
                        w.paint_quad(fill(
                            Bounds::new(point(x, row.top), size(end - x, h)),
                            rgb(0x345b63),
                        ));
                    }
                }
                if focus.is_focused(w) {
                    for caret in &selections {
                        if caret != &selection
                            && caret.is_empty()
                            && (row.bytes.start..=row.bytes.end).contains(&caret.start)
                        {
                            w.paint_quad(fill(
                                Bounds::new(
                                    point(row.x(caret.start), row.top + px(2.)),
                                    size(px(2.), h - px(4.)),
                                ),
                                rgb(0x70e4c1),
                            ));
                        }
                    }
                }
                if let Some(m) = &marked
                    && m.start <= row.bytes.end
                    && m.end > row.bytes.start
                {
                    w.paint_quad(fill(
                        Bounds::new(
                            point(row.x(m.start), row.top + h - px(2.)),
                            size(row.x(m.end) - row.x(m.start), px(1.)),
                        ),
                        rgb(0x70e4c1),
                    ));
                }
                let _ = row.line.paint(
                    point(row.left, row.top),
                    h,
                    gpui::TextAlign::Left,
                    None,
                    w,
                    cx,
                );
                if current && selection.is_empty() && focus.is_focused(w) {
                    w.paint_quad(fill(
                        Bounds::new(
                            point(row.x(caret), row.top + px(2.)),
                            size(px(2.), h - px(4.)),
                        ),
                        rgb(0x70e4c1),
                    ));
                }
            });
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let role = match self.context {
            "CodeEditor" => gpui::Role::MultilineTextInput,
            "ToolSearch" => gpui::Role::SearchInput,
            _ => gpui::Role::TextInput,
        };
        div()
            .id(("text-input", cx.entity_id()))
            .role(role)
            .aria_label(super::locale::tr(self.label))
            .flex()
            .key_context(self.context)
            .track_focus(&self.focus_handle(cx))
            .focus_visible(|style| style.bg(rgb(0x22433f)))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::select_occurrences))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .size_full()
            .overflow_hidden()
            .font_family(if cfg!(target_os = "macos") {
                "Menlo"
            } else if cfg!(windows) {
                "Consolas"
            } else {
                "monospace"
            })
            .on_scroll(cx.listener(|s, event: &gpui::ScrollEvent, _, cx| {
                s.scroll -= event.delta.pixel_delta(px(HEIGHT));
                s.reveal = false;
                cx.notify();
            }))
            .child(TextElement { input: cx.entity() })
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

pub fn register_keys(cx: &mut App) {
    cx.bind_keys([
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-shift-l", SelectOccurrences, Some("CodeEditor")),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-l", SelectOccurrences, Some("CodeEditor")),
    ]);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, None),
        KeyBinding::new("delete", Delete, None),
        KeyBinding::new("left", Left, None),
        KeyBinding::new("right", Right, None),
        KeyBinding::new("up", Up, None),
        KeyBinding::new("down", Down, None),
        KeyBinding::new("shift-left", SelectLeft, None),
        KeyBinding::new("shift-right", SelectRight, None),
        KeyBinding::new("shift-up", SelectUp, None),
        KeyBinding::new("shift-down", SelectDown, None),
        KeyBinding::new("home", Home, None),
        KeyBinding::new("end", End, None),
        KeyBinding::new("enter", Newline, Some("TextInput")),
        KeyBinding::new("enter", Newline, Some("CodeEditor")),
    ]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-a", SelectAll, None),
        KeyBinding::new("cmd-v", Paste, None),
        KeyBinding::new("cmd-c", Copy, None),
        KeyBinding::new("cmd-x", Cut, None),
        KeyBinding::new("cmd-z", Undo, None),
        KeyBinding::new("cmd-shift-z", Redo, None),
    ]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("ctrl-a", SelectAll, None),
        KeyBinding::new("ctrl-v", Paste, None),
        KeyBinding::new("ctrl-c", Copy, Some("TextInput")),
        KeyBinding::new("ctrl-c", Copy, Some("CodeEditor")),
        KeyBinding::new("ctrl-x", Cut, None),
        KeyBinding::new("ctrl-z", Undo, None),
        KeyBinding::new("ctrl-shift-z", Redo, None),
    ]);
}
