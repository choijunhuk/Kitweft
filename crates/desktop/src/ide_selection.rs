use super::*;
use kitweft_core::ide_bridge::Snapshot;

fn position(text: &str, byte: usize) -> Option<(u32, u32)> {
    let prefix = text.get(..byte)?;
    if prefix.ends_with('\r') && text[byte..].starts_with('\n') {
        return None;
    }
    Some((
        u32::try_from(prefix.bytes().filter(|b| *b == b'\n').count() + 1).ok()?,
        u32::try_from(prefix.rsplit('\n').next()?.encode_utf16().count() + 1).ok()?,
    ))
}

use kitweft_core::ide_bridge::offset;

impl Workspace {
    pub(super) fn prepare_ide_selection(&mut self, cx: &mut Context<Self>) {
        let snapshot = (|| {
            let doc = self.document.as_ref()?;
            let input = self.input.read(cx);
            let range = input.single_range()?;
            let (line, column) = position(input.value(), range.start)?;
            let (end_line, end_column) = position(input.value(), range.end)?;
            Some(Snapshot {
                relative: doc
                    .path()
                    .strip_prefix(self.root.canonicalize().ok()?)
                    .ok()?
                    .to_owned(),
                line,
                column,
                end_line,
                end_column,
                diagnostics: self
                    .diagnostics
                    .iter()
                    .take(64)
                    .map(|(_, item)| item.clone())
                    .collect(),
            })
        })();
        let Some(snapshot) = snapshot else {
            self.notice = "Choose a single selection in a project file".into();
            cx.notify();
            return;
        };
        self.show_tool(Pane::IdeBridge, cx);
        if self.pane != Pane::IdeBridge {
            return;
        }
        let Some(doc) = self.document.as_ref() else {
            return;
        };
        if let Err(e) = self
            .ide_bridge
            .update(cx, |b, cx| b.set_selection(snapshot, doc.text(), cx))
        {
            self.notice = e.to_string();
        }
        cx.notify();
    }

    pub(super) fn open_ide_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let snapshot = match self.ide_bridge.read(cx).reviewed_external(cx) {
            Ok(value) => value,
            Err(e) => {
                self.notice = e.to_string();
                cx.notify();
                return;
            }
        };
        self.open_location(snapshot, w, cx);
    }
    pub(super) fn open_debug_location(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.debugger.read(cx).stopped_location() {
            Ok(snapshot) => self.open_location(snapshot, w, cx),
            Err(error) => {
                self.notice = error.to_string();
                cx.notify();
            }
        }
    }
    fn open_location(&mut self, snapshot: Snapshot, w: &mut Window, cx: &mut Context<Self>) {
        let Ok(root) = self.root.canonicalize() else {
            self.notice = "Project folder unavailable".into();
            cx.notify();
            return;
        };
        let path = root.join(snapshot.relative);
        if self
            .buffers
            .iter()
            .any(|b| b.document.path() == path && b.dirty(cx))
        {
            self.notice = "Save the open tab before applying an external position".into();
            cx.notify();
            return;
        }
        self.show_tool(Pane::Files, cx);
        if self.pane != Pane::Files {
            return;
        }
        self.open_file(path.clone(), w, cx);
        if self.document.as_ref().is_none_or(|d| d.path() != path) {
            return;
        }
        if self.document.as_ref().is_none_or(|doc| {
            !path
                .metadata()
                .is_ok_and(|meta| meta.len() <= 2 * 1024 * 1024)
                || !Document::open(&root, &path).is_ok_and(|fresh| fresh.text() == doc.text())
        }) {
            self.notice = "File changed outside the editor. Reopen it before navigating.".into();
            cx.notify();
            return;
        }
        let ok = self.input.update(cx, |input, cx| {
            let text = input.value();
            let Some(start) = offset(text, snapshot.line, snapshot.column) else {
                return false;
            };
            let Some(end) = offset(text, snapshot.end_line, snapshot.end_column) else {
                return false;
            };
            input.select_location(start..end, w, cx)
        });
        if !ok {
            self.notice = "IDE selection no longer matches this file".into();
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ide_positions_roundtrip_multilingual_text() {
        use super::{offset, position};
        let text = "가😀e\u{301}\r\n끝\n";
        for byte in (0..=text.len()).filter(|i| text.is_char_boundary(*i)) {
            if byte == text.find('\n').unwrap() {
                assert!(position(text, byte).is_none());
                continue;
            }
            let (line, column) = position(text, byte).unwrap();
            assert_eq!(offset(text, line, column), Some(byte));
        }
        for (line, col) in [(1, 3), (0, 1), (1, 0), (1, 7), (4, 1), (u32::MAX, 1)] {
            assert_eq!(offset(text, line, col), None);
        }
    }
}
