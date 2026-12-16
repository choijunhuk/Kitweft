use super::{MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::ide_bridge::{Bridge, CodeLocation, Side, Snapshot, checked_text};
use kitweft_core::layout::Program;
use std::{io, path::PathBuf};
pub struct IdeBridge {
    root: PathBuf,
    folder: Entity<TextInput>,
    file: Entity<TextInput>,
    line: Entity<TextInput>,
    column: Entity<TextInput>,
    received: Option<(Snapshot, String)>,
    outgoing: Option<(Snapshot, String)>,
    diagnostics: bool,
    code: Option<CodeLocation>,
    note: String,
    programs: Option<(&'static str, &'static str)>,
}
impl IdeBridge {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self{root,programs:None,folder:cx.new(|cx|TextInput::new(cx,"Exchange folder")),file:cx.new(|cx|TextInput::new(cx,"Project-relative file")),line:cx.new(|cx|TextInput::new(cx,"Line")),column:cx.new(|cx|TextInput::new(cx,"Column")),received:None,outgoing:None,diagnostics:false,code:None,note:"Choose a local exchange folder outside this project. Exchange only file positions and diagnostics.".into()}
    }
    pub(super) fn load_programs(&mut self, cx: &mut Context<Self>) {
        self.code = None;
        match Program::Editor
            .load(&self.root)
            .and_then(|editor| Ok((editor, Program::Shell.load(&self.root)?)))
        {
            Ok(pair) => self.programs = Some(pair),
            Err(e) => {
                self.programs = None;
                self.note = e.to_string();
            }
        }
        cx.notify();
    }

    fn select_program(&mut self, program: Program, choice: &'static str, cx: &mut Context<Self>) {
        let Some((editor, shell)) = self.programs else {
            return;
        };
        let previous = if program == Program::Editor {
            editor
        } else {
            shell
        };
        let result = program.select(&self.root, previous, choice);
        self.load_programs(cx);
        self.note = match result {
            Ok(()) => super::locale::tr("Project preference saved. Nothing launched.").into(),
            Err(e) => e.to_string(),
        };
        cx.notify();
    }
    fn choices(
        &self,
        program: Program,
        current: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let label = if program == Program::Editor {
            "External editor"
        } else {
            "New local shells"
        };
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(super::locale::tr(label))
            .children(program.choices().iter().copied().map(|name| {
                button(name)
                    .when(name == current, |d| d.text_color(rgb(MINT)).underline())
                    .on_click(cx.listener(move |s, _, _, cx| s.select_program(program, name, cx)))
            }))
    }
    pub fn busy(&self) -> bool {
        false
    }
    pub fn reviewed_external(&self, cx: &App) -> io::Result<Snapshot> {
        let (reviewed, text) = self
            .received
            .as_ref()
            .ok_or_else(|| io::Error::other("Read an external selection first"))?;
        let bridge = self.bridge(cx)?;
        let fresh = bridge.read(Side::External)?;
        if &fresh != reviewed || checked_text(&self.root, &fresh)? != *text {
            return Err(io::Error::other("External selection changed · read again"));
        }
        bridge.validate_snapshot(&fresh)?;
        Ok(fresh)
    }
    pub fn set_selection(
        &mut self,
        snapshot: Snapshot,
        expected: &str,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        self.outgoing = None;
        self.code = None;
        self.diagnostics = false;
        let saved = checked_text(&self.root, &snapshot)?;
        if saved != expected {
            return Err(io::Error::other(
                "Editor differs from disk. Reopen the file before sending.",
            ));
        }
        self.file.update(cx, |f, cx| {
            f.set(snapshot.relative.to_string_lossy().to_string(), cx)
        });
        self.line
            .update(cx, |f, cx| f.set(snapshot.line.to_string(), cx));
        self.column
            .update(cx, |f, cx| f.set(snapshot.column.to_string(), cx));
        self.outgoing = Some((snapshot, saved));
        cx.notify();
        Ok(())
    }
    fn bridge(&self, cx: &App) -> io::Result<Bridge> {
        Bridge::new(&self.root, &PathBuf::from(self.folder.read(cx).value()))
    }
    fn position(&self, cx: &App) -> io::Result<Snapshot> {
        if [&self.file, &self.line, &self.column]
            .iter()
            .any(|f| f.read(cx).is_composing())
        {
            return Err(io::Error::other(
                "Finish input before reviewing the position",
            ));
        }
        let line: u32 = self
            .line
            .read(cx)
            .value()
            .trim()
            .parse()
            .map_err(|_| io::Error::other("Invalid line"))?;
        let column: u32 = self
            .column
            .read(cx)
            .value()
            .trim()
            .parse()
            .map_err(|_| io::Error::other("Invalid column"))?;
        let mut snapshot = Snapshot {
            relative: PathBuf::from(self.file.read(cx).value()),
            line,
            column,
            end_line: line,
            end_column: column,
            diagnostics: vec![],
        };
        if let Some((saved, text)) = &self.outgoing
            && saved.relative == snapshot.relative
            && saved.line == snapshot.line
            && saved.column == snapshot.column
        {
            if checked_text(&self.root, saved)? != *text {
                return Err(io::Error::other(
                    "Source changed. Prepare the selection again.",
                ));
            }
            snapshot = saved.clone();
            if !self.diagnostics {
                snapshot.diagnostics.clear();
            }
        } else if self.diagnostics {
            return Err(io::Error::other(
                "File or cursor changed. Prepare diagnostics again.",
            ));
        } else {
            checked_text(&self.root, &snapshot)?;
        }
        Ok(snapshot)
    }
    fn code_location(&mut self, confirm: bool, cx: &mut Context<Self>) {
        let result = (|| -> io::Result<String> {
            if self.programs.map(|p| p.0) != Some(Program::Editor.load(&self.root)?) {
                self.load_programs(cx);
                return Err(io::Error::other(
                    "Editor preference changed. Review the destination again.",
                ));
            }
            let position = self.position(cx)?;
            if confirm {
                let review = self
                    .code
                    .take()
                    .ok_or_else(|| io::Error::other("Preview the editor location first"))?;
                review.open(position)?;
                Ok("Editor launch requested · check the editor".into())
            } else {
                self.code = Some(CodeLocation::review(&self.root, position)?);
                Ok("Review the editor executable and cursor location".into())
            }
        })();
        if result.is_err() {
            self.code = None;
        }
        self.note = result.unwrap_or_else(|e| e.to_string());
        cx.notify();
    }
    fn send(&mut self, cx: &mut Context<Self>) {
        if [&self.folder, &self.file, &self.line, &self.column]
            .iter()
            .any(|f| f.read(cx).is_composing())
        {
            self.note = "Finish input before sending".into();
            cx.notify();
            return;
        }
        let result = (|| -> io::Result<()> {
            let bridge = self.bridge(cx)?;
            let snapshot = self.position(cx)?;
            bridge.publish(Side::Kitweft, &snapshot)
        })();
        self.diagnostics = false;
        self.note = result
            .map(|_| "Selection sent locally · no IDE launched".to_owned())
            .unwrap_or_else(|e| e.to_string());
        cx.notify();
    }
    fn receive(&mut self, cx: &mut Context<Self>) {
        if self.folder.read(cx).is_composing() {
            return;
        }
        self.received = None;
        let result = self
            .bridge(cx)
            .and_then(|b| b.read(Side::External))
            .and_then(|s| Ok((s.clone(), checked_text(&self.root, &s)?)));
        match result {
            Ok(value) => {
                self.note = "External selection received · review before opening".into();
                self.received = Some(value)
            }
            Err(e) => {
                self.note = format!("Read failed · {e}. Previous selection is stale.");
            }
        }
        cx.notify();
    }
}
impl Render for IdeBridge {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .id("ide-bridge-panel")
            .overflow_y_scroll()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .text_sm()
            .bg(rgb(0x11161c))
            .child(
                div()
                    .text_lg()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Local IDE bridge")),
            )
            .when_some(self.programs, |panel, (editor, shell)| {
                panel
                    .child(self.choices(Program::Editor, editor, cx))
                    .child(self.choices(Program::Shell, shell, cx))
            })
            .child(div().text_color(rgb(MUTED)).child(self.note.clone()))
            .child(super::locale::tr("Exchange folder (absolute path)"))
            .child(div().h(px(32.)).child(self.folder.clone()))
            .child(super::locale::tr("Project-relative file"))
            .child(div().h(px(32.)).child(self.file.clone()))
            .child(super::locale::tr("Line and column"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().w(px(100.)).h(px(32.)).child(self.line.clone()))
                    .child(div().w(px(100.)).h(px(32.)).child(self.column.clone())),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("Review editor location")
                            .on_click(cx.listener(|s, _, _, cx| s.code_location(false, cx))),
                    )
                    .child(button("Send selection").on_click(cx.listener(|s, _, _, cx| s.send(cx))))
                    .child(
                        button("Read external").on_click(cx.listener(|s, _, _, cx| s.receive(cx))),
                    ),
            );
        if let Some(plan) = &self.code {
            panel = panel.child(plan.description()).child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("Open in selected editor")
                            .on_click(cx.listener(|s, _, _, cx| s.code_location(true, cx))),
                    )
                    .child(button("Cancel").on_click(cx.listener(|s, _, _, cx| {
                        s.code = None;
                        s.note.clear();
                        cx.notify();
                    }))),
            );
        }
        if let Some((snapshot, _)) = &self.outgoing
            && !snapshot.diagnostics.is_empty()
        {
            panel = panel.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button(if self.diagnostics {
                            "Exclude diagnostics"
                        } else {
                            "Include diagnostics"
                        })
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.diagnostics = !s.diagnostics;
                            s.code = None;
                            cx.notify();
                        })),
                    )
                    .child(format!(
                        "{} diagnostics · first 64 only",
                        snapshot.diagnostics.len()
                    )),
            );
            if self.diagnostics {
                for d in &snapshot.diagnostics {
                    panel = panel.child(format!(
                        "{} · {}:{} · {}",
                        d.severity, d.line, d.column, d.message
                    ));
                }
            }
        }
        if let Some((s, _)) = &self.received {
            panel = panel.child(format!(
                "{}:{}:{} to {}:{}",
                s.relative.display(),
                s.line,
                s.column,
                s.end_line,
                s.end_column
            ));
            for d in &s.diagnostics {
                panel = panel.child(format!(
                    "{} at {}:{} · {}",
                    d.severity, d.line, d.column, d.message
                ));
            }
        }
        panel
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl IdeBridge {
    pub(super) fn fixture_receive(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        self.folder
            .update(cx, |f, cx| f.set(path.display().to_string(), cx));
        self.receive(cx);
        self.reviewed_external(cx).unwrap();
    }
    pub(super) fn fixture_send(&mut self, include: bool, cx: &mut Context<Self>) {
        self.diagnostics = include;
        self.send(cx);
        let sent = self.bridge(cx).unwrap().read(Side::Kitweft).unwrap();
        assert_eq!(sent.end_column, 3);
        assert_eq!(sent.diagnostics.len(), usize::from(include));
    }
}

#[cfg(all(unix, test, feature = "window-test"))]
#[allow(dead_code)]
impl IdeBridge {
    pub(super) fn fixture_programs(&mut self, step: usize, cx: &mut Context<Self>) {
        assert!(self.programs.is_some());
        match step {
            0 => {
                self.select_program(Program::Editor, "Cursor", cx);
                self.select_program(Program::Shell, "bash", cx);
                assert_eq!(self.programs, Some(("Cursor", "bash")));
                self.file
                    .update(cx, |f, cx| f.set("example.txt".into(), cx));
                self.line.update(cx, |f, cx| f.set("2".into(), cx));
                self.column.update(cx, |f, cx| f.set("1".into(), cx));
                self.code_location(false, cx);
                assert!(self.code.is_some(), "{}", self.note);
                Program::Editor
                    .select(&self.root, "Cursor", "VSCodium")
                    .unwrap();
                self.code_location(true, cx);
                assert!(self.code.is_none() && !self.note.contains("launch requested"));
                self.load_programs(cx);
                self.select_program(Program::Editor, "Cursor", cx);
                self.code_location(false, cx);
                assert!(self.code.is_some(), "{}", self.note);
                self.code_location(true, cx);
                assert!(self.note.contains("launch requested"), "{}", self.note);
            }
            _ => self.select_program(Program::Shell, "zsh", cx),
        }
    }
}
