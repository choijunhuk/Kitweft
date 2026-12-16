use super::{MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::debugger::{Debugger as Session, Launch};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const FIELD_NAMES: [&str; 4] = [
    "Absolute lldb-dap path",
    "Executable in project",
    "Source in project",
    "Breakpoint line",
];

pub struct Debugger {
    root: PathBuf,
    fields: [Entity<TextInput>; 4],
    preview: Option<Launch>,
    session: Option<Session>,
    delayed: Option<String>,
    quiet: bool,
    note: String,
    report: Vec<String>,
}
impl Debugger {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            root,
            fields: FIELD_NAMES.map(|label| cx.new(|cx| TextInput::new(cx, label))),
            preview: None,
            session: None,
            delayed: None,
            quiet: false,
            note: "Choose a trusted LLDB adapter and a local executable.".into(),
            report: vec![],
        }
    }
    pub fn busy(&self) -> bool {
        self.session.is_some()
    }
    pub(super) fn stopped_location(&self) -> std::io::Result<kitweft_core::ide_bridge::Snapshot> {
        self.session
            .as_ref()
            .ok_or_else(|| std::io::Error::other("No active debugger"))?
            .stopped_location()
    }
    fn plan(&self, cx: &App) -> std::io::Result<Launch> {
        if self.fields.iter().any(|f| f.read(cx).is_composing()) {
            return Err(std::io::Error::other("Finish input first"));
        }
        let [adapter, program, source, line] =
            self.fields.each_ref().map(|f| f.read(cx).value().trim());
        Launch::review(
            &self.root,
            Path::new(adapter),
            Path::new(program),
            Path::new(source),
            line.parse().map_err(std::io::Error::other)?,
        )
    }
    fn prepare(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.preview = None;
        match self.plan(cx) {
            Ok(launch) => {
                self.note = format!(
                    "Launch runs local code with your account. Review before continuing.\n{}",
                    launch.description()
                );
                self.preview = Some(launch)
            }
            Err(e) => self.note = e.to_string(),
        }
        cx.notify();
    }
    fn launch(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(launch) = self.preview.take() else {
            return;
        };
        if self.plan(cx).as_ref().ok() != Some(&launch) {
            self.note = "Target changed · preview again".into();
            cx.notify();
            return;
        }
        match Session::start(&launch) {
            Err(e) => self.note = e.to_string(),
            Ok(session) => {
                self.session = Some(session);
                self.delayed = None;
                self.quiet = false;
                self.report.clear();
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        if !this
                            .update(cx, |s, cx| {
                                let Some(session) = &mut s.session else {
                                    return false;
                                };
                                let revision = session.revision;
                                let result = session.poll(&launch);
                                if !matches!(result, Ok(true)) {
                                    if let Some(cmd) = s.delayed.take() {
                                        session.lines.push(format!(
                                            "{} · {cmd}",
                                            super::locale::tr("Delayed debugger request")
                                        ));
                                    }
                                    s.report = std::mem::take(&mut session.lines);
                                    s.note = result
                                        .err()
                                        .map(|e| e.to_string())
                                        .unwrap_or_else(|| session.state.clone());
                                    s.session = None;
                                    s.quiet = false;
                                    cx.notify();
                                    return false;
                                }
                                let delayed = session.delayed_request();
                                if s.delayed.as_deref() != delayed
                                    || s.quiet != session.quiet_running()
                                {
                                    s.quiet = session.quiet_running();
                                    s.delayed = delayed.map(str::to_owned);
                                    cx.notify();
                                }
                                if revision != session.revision || s.note != session.state {
                                    s.note = session.state.clone();
                                    cx.notify()
                                }
                                true
                            })
                            .unwrap_or(false)
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
        }
        cx.notify();
    }
}
impl Render for Debugger {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .id("debugger")
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .text_sm()
            .child(
                div()
                    .text_lg()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("LLDB · Debug Adapter Protocol")),
            )
            .child(div().text_color(rgb(MUTED)).child(self.note.clone()));
        if let Some(command) = &self.delayed {
            panel = panel.child(div().text_color(rgb(0xffbc87)).child(format!(
                "{} · {command} · {}",
                super::locale::tr("Delayed debugger request"),
                super::locale::tr("Wait or choose Stop. The command will not be repeated.")
            )));
        }
        if self.quiet {
            panel = panel.child(div().text_color(rgb(MUTED)).child(super::locale::tr(
                "Running without output for 15 seconds. Pause to inspect the current location.",
            )));
        }
        if self.busy() {
            let mut row = div().flex().flex_wrap().gap_2();
            for (name, cmd) in [
                ("Continue", "continue"),
                ("Pause", "pause"),
                ("Step over", "next"),
                ("Step in", "stepIn"),
                ("Step out", "stepOut"),
                ("Stop", "disconnect"),
            ] {
                row = row.child(button(name).on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(session) = &mut s.session {
                        let op = if cmd == "disconnect" {
                            session.stop()
                        } else {
                            session.control(cmd)
                        };
                        if let Err(e) = op {
                            s.note = e.to_string();
                            cx.notify()
                        }
                    }
                })));
            }
            panel = panel.child(row);
        } else {
            for (index, name) in FIELD_NAMES.iter().enumerate() {
                panel = panel.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().w(px(180.)).child(super::locale::tr(name)))
                        .child(
                            div()
                                .flex_1()
                                .h(px(26.))
                                .bg(rgb(0x17232b))
                                .child(self.fields[index].clone()),
                        ),
                );
            }
            panel = panel
                .child(button("Review launch").on_click(cx.listener(|s, _, _, cx| s.prepare(cx))))
                .when(self.preview.is_some(), |d| {
                    d.child(
                        button("Confirm launch").on_click(cx.listener(|s, _, _, cx| s.launch(cx))),
                    )
                });
        }
        let lines = self.session.as_ref().map_or(&self.report, |s| &s.lines);
        panel.child(
            div()
                .id("debug-log")
                .flex_1()
                .overflow_y_scroll()
                .children(lines.iter().cloned().map(|line| div().child(line))),
        )
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Debugger {
    pub(super) fn fixture_launch(&mut self, adapter: &str, cx: &mut Context<Self>) {
        for (field, value) in self.fields.iter().zip([adapter, "fixture", "main.rs", "3"]) {
            field.update(cx, |input, cx| input.set(value.into(), cx));
        }
        self.prepare(cx);
        assert!(self.preview.is_some(), "{}", self.note);
        self.launch(cx);
        assert!(self.session.is_some(), "{}", self.note);
    }
    pub(super) fn fixture_reach_source(&mut self, entered: &mut bool) -> bool {
        let session = self.session.as_mut().expect(&self.note);
        if session.stopped_location().is_ok_and(|p| p.line == 3) {
            return true;
        }
        if !*entered
            && session.state == "Stopped"
            && session.lines.iter().any(|line| line.contains("   "))
        {
            session.control("continue").unwrap();
            *entered = true;
        }
        false
    }
    pub(super) fn fixture_quiet(&mut self, resumes: &mut usize) -> bool {
        let session = self.session.as_mut().expect(&self.note);
        // A macro can map several instructions to the same breakpoint line.
        if session.stopped_location().is_ok_and(|p| p.line == 3) {
            *resumes += 1;
            assert!(*resumes <= 6, "Repeated breakpoint without progress");
            session.control("continue").unwrap();
        }
        self.quiet
            && self.delayed.is_none()
            && session.state == "Running"
            && session.lines.iter().any(|s| s.contains("KITWEFT_DAP_42"))
    }
    pub(super) fn fixture_stop(&mut self) {
        self.session.as_mut().unwrap().stop().unwrap();
    }
    pub(super) fn fixture_finished(&self) -> bool {
        if self.session.is_some() {
            return false;
        }
        assert!(
            matches!(self.note.as_str(), "Exited" | "Disconnected"),
            "{}",
            self.note
        );
        true
    }
}
