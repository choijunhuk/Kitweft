use super::{MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::large_file::{LargeFile as Source, SaveOutcome};
use std::path::PathBuf;

pub struct LargeFile {
    path: PathBuf,
    source: Option<Source>,
    text: Entity<TextInput>,
    note: String,
    loading: bool,
    conflicted_draft: bool,
    discard_armed: Option<String>,
}
impl LargeFile {
    pub fn new(root: PathBuf, path: PathBuf, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| TextInput::new(cx, "File contents"));
        text.update(cx, |i, cx| {
            i.set_language(
                path.extension().and_then(|s| s.to_str()).unwrap_or("txt"),
                cx,
            )
        });
        let opening_path = path.clone();
        let job = cx
            .background_executor()
            .spawn(async move { Source::open(&root, &opening_path) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.loading = false;
                match result {
                    Ok(source) => {
                        s.text
                            .update(cx, |i, cx| i.set(source.window().text.clone(), cx));
                        s.note = "Ready · 64 KiB window".into();
                        s.source = Some(source);
                    }
                    Err(e) => s.note = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
        Self {
            path,
            source: None,
            text,
            note: "Opening large file…".into(),
            loading: true,
            conflicted_draft: false,
            discard_armed: None,
        }
    }
    pub fn busy(&self, cx: &App) -> bool {
        self.loading
            || self.conflicted_draft
            || (self.source.is_none() && !self.text.read(cx).value().is_empty())
            || self.source.as_ref().is_some_and(|s| {
                self.text.read(cx).value() != s.window().text || self.text.read(cx).is_composing()
            })
    }
    fn navigate(&mut self, next: bool, cx: &mut Context<Self>) {
        self.discard_armed = None;
        if self.busy(cx) {
            self.note = "Save or discard this chunk first".into();
            cx.notify();
            return;
        }
        let Some(source) = &mut self.source else {
            return;
        };
        let result = if next {
            source.next_window()
        } else {
            source.previous()
        };
        match result {
            Ok(true) => {
                self.text
                    .update(cx, |i, cx| i.set(source.window().text.clone(), cx));
                self.note = format!("Bytes {}–{}", source.window().start, source.window().end);
            }
            Ok(false) => self.note = "End of file".into(),
            Err(e) => self.note = e.to_string(),
        }
        cx.notify();
    }
    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        self.discard_armed = None;
        if self.loading || self.text.read(cx).is_composing() {
            return;
        }
        if self.conflicted_draft {
            self.note = "Newer draft preserved · copy it before discarding".into();
            cx.notify();
            return;
        }
        let Some(source) = self.source.as_ref() else {
            return;
        };
        let expected = source.window().text.clone();
        let replacement = self.text.read(cx).value().to_owned();
        if expected == replacement {
            self.note = "No chunk changes to save".into();
            cx.notify();
            return;
        }
        let Some(mut source) = self.source.take() else {
            self.note = "Reopen the file before saving".into();
            cx.notify();
            return;
        };
        self.loading = true;
        self.note = "Saving reviewed chunk…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let result = source.replace_chunk(&expected, &replacement);
            (source, result, replacement)
        });
        cx.spawn(async move |this, cx| {
            let (source, result, submitted) = job.await;
            let _ = this.update(cx, |s, cx| {
                s.loading = false;
                match result {
                    Ok(SaveOutcome::Ready) if s.text.read(cx).value() == submitted => {
                        s.text
                            .update(cx, |i, cx| i.set(source.window().text.clone(), cx));
                        s.note = "Chunk saved · returned to first window".into();
                    }
                    Ok(SaveOutcome::Ready) => {
                        s.conflicted_draft = true;
                        s.note = "Saved submitted chunk · newer typing preserved as a draft".into();
                    }
                    Ok(SaveOutcome::SavedNeedsReload(error)) => {
                        s.conflicted_draft = s.text.read(cx).value() != submitted;
                        if !s.conflicted_draft {
                            s.text.update(cx, |i, cx| i.set(String::new(), cx));
                        }
                        s.note =
                            format!("File saved, but reload failed · {error}. Reopen the file.");
                        s.source = None;
                        cx.notify();
                        return;
                    }
                    Err(e) => s.note = format!("Save refused · {e}"),
                }
                s.source = Some(source);
                cx.notify();
            });
        })
        .detach();
    }
    fn discard(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        if !self.busy(cx) {
            self.discard_armed = None;
            self.note = "No unsaved chunk draft".into();
        } else if self.discard_armed.as_deref() != Some(self.text.read(cx).value()) {
            self.discard_armed = Some(self.text.read(cx).value().to_owned());
            self.note = "Click Discard draft again to lose unsaved chunk edits".into();
        } else if let Some(source) = &self.source {
            self.text
                .update(cx, |i, cx| i.set(source.window().text.clone(), cx));
            self.discard_armed = None;
            self.conflicted_draft = false;
            self.note = "Chunk draft discarded".into();
        } else {
            self.text.update(cx, |i, cx| i.set(String::new(), cx));
            self.discard_armed = None;
            self.conflicted_draft = false;
            self.note = "Draft discarded · reopen the file".into();
        }
        cx.notify();
    }
}
impl Render for LargeFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let range = self.source.as_ref().map_or("No file loaded".into(), |s| {
            format!(
                "Bytes {}–{} · 64 KiB chunks",
                s.window().start,
                s.window().end
            )
        });
        div()
            .id("large-file")
            .size_full()
            .flex()
            .flex_col()
            .p_3()
            .gap_2()
            .child(
                div()
                    .text_color(rgb(MINT))
                    .child(self.path.display().to_string()),
            )
            .child(div().text_color(rgb(MUTED)).child(range))
            .child(div().text_color(rgb(MUTED)).child(self.note.clone()))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("Previous chunk")
                            .on_click(cx.listener(|s, _, _, cx| s.navigate(false, cx))),
                    )
                    .child(
                        button("Next chunk")
                            .on_click(cx.listener(|s, _, _, cx| s.navigate(true, cx))),
                    )
                    .child(button("Save chunk").on_click(cx.listener(|s, _, _, cx| s.save(cx))))
                    .child(
                        button("Discard draft").on_click(cx.listener(|s, _, _, cx| s.discard(cx))),
                    ),
            )
            .when(!self.loading, |d| {
                d.child(div().flex_1().min_h_0().child(self.text.clone()))
            })
    }
}
