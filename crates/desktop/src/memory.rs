use super::{MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::memory::{self, Note};
use std::path::PathBuf;

pub(super) struct AnswerDraft {
    pub source: String,
    pub text: String,
}
pub struct AttachNote(pub Note);
impl EventEmitter<AttachNote> for Memory {}
pub struct PrepareNote(pub Note);
impl EventEmitter<PrepareNote> for Memory {}
pub struct Memory {
    root: PathBuf,
    scope: String,
    subject: Entity<TextInput>,
    title: Entity<TextInput>,
    summary: Entity<TextInput>,
    source: Entity<TextInput>,
    query: Entity<TextInput>,
    rows: Vec<Note>,
    notice: String,
}
impl Memory {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let (rows, notice) = match memory::search(&root, "project", "") {
            Ok(rows) => (rows, String::new()),
            Err(error) => (vec![], error.to_string()),
        };
        Self {
            root,
            scope: "project".into(),
            subject: cx.new(|cx| TextInput::new(cx, "Subject")),
            title: cx.new(|cx| TextInput::new(cx, "Title")),
            summary: cx.new(|cx| TextInput::new(cx, "Summary")),
            source: cx.new(|cx| TextInput::new(cx, "Source")),
            query: cx.new(|cx| TextInput::new(cx, "Search notes")),
            rows,
            notice,
        }
    }
    pub fn busy(&self, cx: &App) -> bool {
        [&self.title, &self.summary, &self.source]
            .iter()
            .any(|f| !f.read(cx).value().is_empty() || f.read(cx).is_composing())
    }
    pub(super) fn prepare_answer(&mut self, note: Note, cx: &mut Context<Self>) {
        self.scope = note.scope;
        self.title.update(cx, |f, cx| f.set(note.title, cx));
        self.summary.update(cx, |f, cx| f.set(note.summary, cx));
        self.source.update(cx, |f, cx| f.set(note.source, cx));
        self.refresh(cx);
        self.notice = super::locale::tr("Review this project draft. Nothing saved or sent.").into();
        cx.notify();
    }
    fn choose(&mut self, kind: &str, cx: &mut Context<Self>) {
        if self.busy(cx) || self.subject.read(cx).is_composing() {
            self.notice = "Save or clear the current draft before changing scope".into();
            cx.notify();
            return;
        }
        let name = self.subject.read(cx).value().trim();
        let scope = if matches!(kind, "global" | "project") {
            kind.to_owned()
        } else {
            format!("{kind}/{name}")
        };
        match memory::search(&self.root, &scope, self.query.read(cx).value()) {
            Ok(rows) => {
                self.scope = scope;
                self.rows = rows;
                self.notice.clear();
            }
            Err(e) => self.notice = e.to_string(),
        }
        cx.notify();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        self.notice = match memory::search(&self.root, &self.scope, self.query.read(cx).value()) {
            Ok(rows) => {
                self.rows = rows;
                format!("{} local notes", self.rows.len())
            }
            Err(e) => {
                self.rows.clear();
                e.to_string()
            }
        };
        cx.notify();
    }
    fn discard(&mut self, cx: &mut Context<Self>) {
        let fields = [&self.title, &self.summary, &self.source];
        if fields.iter().any(|field| field.read(cx).is_composing()) {
            return;
        }
        for field in fields {
            field.update(cx, |f, cx| f.set(String::new(), cx));
        }
        self.notice.clear();
        cx.notify();
    }
    fn save(&mut self, cx: &mut Context<Self>) {
        if [&self.title, &self.summary, &self.source]
            .iter()
            .any(|f| f.read(cx).is_composing())
        {
            self.notice = "Finish text composition first".into();
            cx.notify();
            return;
        }
        let note = Note {
            title: self.title.read(cx).value().to_owned(),
            summary: self.summary.read(cx).value().to_owned(),
            source: self.source.read(cx).value().to_owned(),
            scope: self.scope.clone(),
        };
        match memory::add(&self.root, &self.scope, note) {
            Ok(()) => {
                self.discard(cx);
                self.refresh(cx);
            }
            Err(e) => {
                self.notice = e.to_string();
                cx.notify();
            }
        }
    }
}
impl Render for Memory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = |label: &'static str, input: Entity<TextInput>| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(95.)).child(label))
                .child(
                    div()
                        .h(px(if label == "Summary" { 138. } else { 30. }))
                        .flex_1()
                        .bg(rgb(0x17232b))
                        .child(input),
                )
        };
        let mut controls = div().flex().gap_2();
        for (label, scope) in [
            ("This project", "project"),
            ("Global", "global"),
            ("Team", "team"),
            ("Person", "person"),
            ("Task", "task"),
        ] {
            controls = controls
                .child(button(label).on_click(cx.listener(move |s, _, _, cx| s.choose(scope, cx))));
        }
        let mut page = div()
            .id("memory-page")
            .size_full()
            .overflow_y_scroll()
            .p_5()
            .gap_2()
            .text_sm()
            .child(
                div()
                    .text_lg()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Local handoff notes")),
            )
            .child(div().text_color(rgb(MUTED)).child(super::locale::tr("Enter a name before choosing Team, Person or Task. Nothing is shared automatically.")))
            .child(field("Scope name",self.subject.clone())).child(controls)
            .child(div().text_color(rgb(MINT)).child(format!("Active scope · {}",self.scope)))
            .child(field("Title", self.title.clone()))
            .child(field("Summary", self.summary.clone()))
            .child(field("Source", self.source.clone()))
            .child(div().flex().gap_2()
                .child(button("Save local note").on_click(cx.listener(|s, _, _, cx| s.save(cx))))
                .child(button("Discard handoff draft").on_click(cx.listener(|s,_,_,cx|s.discard(cx)))))
            .child(field("Search", self.query.clone()))
            .child(button("Search notes").on_click(cx.listener(|s, _, _, cx| s.refresh(cx))))
            .child(div().text_color(rgb(MUTED)).child(self.notice.clone()));
        for (i, note) in self.rows.iter().enumerate() {
            let attached = note.clone();
            let copied = note.clone();
            let prepared = note.clone();
            page =
                page.child(
                    div()
                        .border_t_1()
                        .border_color(rgb(0x26343d))
                        .py_2()
                        .child(div().text_color(rgb(MINT)).child(note.title.clone()))
                        .child(div().child(note.summary.clone()))
                        .child(
                            div()
                                .text_color(rgb(MUTED))
                                .child(format!("Source · {} · {}", note.source, note.scope)),
                        )
                        .child(
                            button("Prepare AI draft")
                                .id(("draft-handoff", i))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if s.scope == prepared.scope {
                                        cx.emit(PrepareNote(prepared.clone()));
                                    }
                                })),
                        )
                        .when(note.scope.starts_with("task/"), |row| {
                            row.child(
                                button("Attach to selected mission task")
                                    .id(("attach-note", i))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if s.scope == attached.scope {
                                            cx.emit(AttachNote(attached.clone()));
                                        }
                                    })),
                            )
                        })
                        .child(button("Copy handoff").id(("copy-handoff", i)).on_click(
                            cx.listener(move |s, _, _, cx| {
                                if s.scope != copied.scope {
                                    return;
                                }
                                match memory::handoff(&s.root, &copied) {
                                    Ok(text) => {
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                        s.notice = "Selected handoff copied".into();
                                    }
                                    Err(e) => {
                                        s.notice = e.to_string();
                                        s.rows.clear();
                                    }
                                }
                                cx.notify();
                            }),
                        )),
                );
        }
        page
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Memory {
    #[cfg(unix)]
    pub(super) fn fixture_codex_note(&self, cx: &App) {
        assert_eq!(self.source.read(cx).value(), "Codex · fixture");
        assert_eq!(self.summary.read(cx).value(), "선택한 답변");
        assert!(!memory::file(&self.root).unwrap().exists());
    }
    pub(super) fn fixture_answer(&mut self, step: usize, cx: &mut Context<Self>) {
        assert_eq!(self.scope, "project");
        assert_eq!(self.summary.read(cx).value(), "검토한 답변");
        assert_eq!(
            self.source.read(cx).value(),
            "Claude Code · example · run 42"
        );
        assert!(!memory::file(&self.root).unwrap().exists());
        if step == 0 {
            self.discard(cx);
            assert!(!self.busy(cx));
            return;
        }
        self.summary
            .update(cx, |f, cx| f.set("edited summary".into(), cx));
        self.save(cx);
        assert!(!self.busy(cx));
        assert_eq!(self.rows.len(), 1);
        cx.emit(PrepareNote(self.rows[0].clone()));
    }
}
