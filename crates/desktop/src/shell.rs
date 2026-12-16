use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::{
    session::ServiceGuard,
    terminal::Terminal,
    transcript::{Diagnostic, Transcript},
};
use std::{path::Path, time::Duration};

actions!(shell, [SendLine, Interrupt]);

pub struct PrepareAnalysis {
    pub source: String,
    pub excerpt: String,
}

pub fn register(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", SendLine, Some("ShellInput")),
        KeyBinding::new("ctrl-c", Interrupt, Some("ShellInput")),
    ]);
}

pub struct Shell {
    terminal: Option<Terminal>,
    guard: Option<ServiceGuard>,
    pub pid: u32,
    pub(super) shell_name: &'static str,
    pub(super) persistent: bool,
    pub input: Entity<TextInput>,
    description: Option<Entity<TextInput>>,
    local_root: Option<std::path::PathBuf>,
    search: Entity<TextInput>,
    search_at: Option<usize>,
    search_query: String,
    split: bool,
    pub output: Transcript,
    scroll: UniformListScrollHandle,
    size: (u16, u16),
    status: String,
    pub command: Option<String>,
    pub(super) remote: Option<String>,
    pub(super) review_pane: Option<super::Pane>,
    ports: String,
    probing: bool,
    stopping: bool,
    next_probe: std::time::Instant,
    failed: bool,
    analysis_preview: Option<String>,
}

impl gpui::EventEmitter<kitweft_core::triggers::Event> for Shell {}
impl gpui::EventEmitter<PrepareAnalysis> for Shell {}
impl gpui::EventEmitter<Diagnostic> for Shell {}
impl Shell {
    pub fn open(root: &Path, window: &mut Window, cx: &mut App) -> std::io::Result<Entity<Self>> {
        Self::launch(root, None, window, cx)
    }

    #[cfg(unix)]
    pub(super) fn persistent(
        root: &Path,
        reattach: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> std::io::Result<Entity<Self>> {
        let size = dimensions(window, false);
        let guard = ServiceGuard::acquire(&root.canonicalize()?, "kitweft:tmux:workspace")?;
        let terminal = Terminal::persistent(root, size.0, size.1, reattach)?;
        let shell = Self::attach_guarded(terminal, None, Some(guard), size, cx);
        shell.update(cx, |s, _| {
            s.local_root = Some(root.to_owned());
            s.persistent = true;
            s.output = Transcript::multiplexed();
        });
        window.focus(&shell.read(cx).input.focus_handle(cx), cx);
        Ok(shell)
    }

    pub fn launch(
        root: &Path,
        command: Option<String>,
        window: &mut Window,
        cx: &mut App,
    ) -> std::io::Result<Entity<Self>> {
        Self::launch_guarded(root, command, None, window, cx)
    }
    pub fn launch_guarded(
        root: &Path,
        command: Option<String>,
        guard: Option<ServiceGuard>,
        window: &mut Window,
        cx: &mut App,
    ) -> std::io::Result<Entity<Self>> {
        let size = dimensions(window, false);
        let terminal = match &command {
            Some(script) => Terminal::service(root, size.0, size.1, script)?,
            None => Terminal::open(root, size.0, size.1)?,
        };
        let shell = Self::attach_guarded(terminal, command, guard, size, cx);
        if shell.read(cx).command.is_none() {
            shell.update(cx, |s, _| s.local_root = Some(root.to_owned()));
            window.focus(&shell.read(cx).input.focus_handle(cx), cx);
        }
        Ok(shell)
    }

    pub fn attach_guarded(
        terminal: Terminal,
        command: Option<String>,
        guard: Option<ServiceGuard>,
        size: (u16, u16),
        cx: &mut App,
    ) -> Entity<Self> {
        let pid = terminal.pid();
        let input = cx.new(|cx| TextInput::command(cx, "Terminal command"));
        let search = cx.new(|cx| TextInput::new(cx, "Find output"));
        cx.new(|cx: &mut Context<Self>| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                    if !this.update(cx, |s, cx| s.poll(cx)).unwrap_or(false) {
                        break;
                    }
                }
            })
            .detach();
            Self {
                shell_name: terminal.shell_name,
                terminal: Some(terminal),
                guard,
                pid,
                persistent: false,
                input,
                description: None,
                local_root: None,
                search,
                search_at: None,
                search_query: String::new(),
                split: false,
                output: Transcript::default(),
                scroll: UniformListScrollHandle::new(),
                size,
                status: String::new(),
                command,
                remote: None,
                review_pane: None,
                ports: "Running".into(),
                probing: false,
                stopping: false,
                next_probe: std::time::Instant::now(),
                failed: false,
                analysis_preview: None,
            }
        })
    }

    pub fn running(&self) -> bool {
        self.stopping || self.terminal.is_some()
    }
    pub(super) fn failed_service(&self) -> bool {
        self.command.is_some() && self.failed && !self.running()
    }

    pub fn can_broadcast(&self) -> bool {
        broadcast_eligible(
            self.command.is_none()
                && self.remote.is_none()
                && !self.persistent
                && self.description.is_none(),
            self.terminal.is_some(),
            self.stopping,
        )
    }

    pub fn set_split(&mut self, split: bool, cx: &mut Context<Self>) {
        if self.split != split {
            self.split = split;
            cx.notify();
        }
    }

    pub fn summary(&self) -> String {
        if self.running() && self.status.is_empty() {
            self.ports.clone()
        } else {
            self.status.clone()
        }
    }

    fn can_analyze(&self) -> bool {
        self.failed
            && !self.running()
            && self.remote.is_none()
            && !self.persistent
            && self.review_pane != Some(super::Pane::Vault)
    }
    fn open_diagnostic(&mut self, kind: Diagnostic, cx: &mut Context<Self>) {
        if self.can_analyze()
            && self.analysis_preview.as_ref().is_some_and(|excerpt| {
                *excerpt == self.output.analysis_excerpt()
                    && Diagnostic::from_excerpt(excerpt).contains(&kind)
            })
        {
            cx.emit(kind);
        } else {
            self.analysis_preview = None;
            self.status = "Output changed · Preview again".into();
            cx.notify();
        }
    }
    fn preview_analysis(&mut self, cx: &mut Context<Self>) {
        if !self.can_analyze() {
            return;
        }
        let excerpt = self.output.analysis_excerpt();
        if excerpt.is_empty() {
            self.status = "No captured output to analyze".into();
        } else {
            self.analysis_preview = Some(excerpt);
        }
        cx.notify();
    }

    fn confirm_analysis(&mut self, cx: &mut Context<Self>) {
        let Some(excerpt) = self.analysis_preview.take() else {
            return;
        };
        if !self.can_analyze() || self.output.analysis_excerpt() != excerpt {
            self.status = "Output changed · Preview again".into();
            cx.notify();
            return;
        }
        cx.emit(PrepareAnalysis {
            source: format!("Terminal PID {} · failed run", self.pid),
            excerpt,
        });
        cx.notify();
    }

    fn find_next(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value();
        if self.search_query != query {
            self.search_query = query.to_owned();
            self.search_at = None;
        }
        let matches = self.output.matching_lines(query);
        if matches.is_empty() {
            self.search_at = None;
            if !query.is_empty() {
                self.status = "No matching output".into();
            }
        } else {
            let next = matches
                .iter()
                .copied()
                .find(|&line| self.search_at.is_none_or(|at| line > at))
                .unwrap_or(matches[0]);
            self.search_at = Some(next);
            self.scroll.scroll_to_item(next, ScrollStrategy::Top);
            self.status = format!(
                "Match {} of {} · line {}",
                matches.iter().position(|&line| line == next).unwrap() + 1,
                matches.len(),
                next + 1
            );
        }
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(mut pty) = self.terminal.take() else {
            return;
        };
        self.stopping = true;
        self.status = "Stopping…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let result = pty.stop();
            let tail = pty.read_available().unwrap_or_default();
            (result, pty, tail)
        });
        cx.spawn(async move |this, cx| {
            let (result, pty, tail) = job.await;
            let _ = this.update(cx, |s, cx| {
                s.output.push(&tail);
                s.stopping = false;
                match result {
                    Ok(()) => {
                        s.status = "Stopped".into();
                        s.guard = None;
                    }
                    Err(e) => {
                        s.status = format!("Stop failed · {e}");
                        s.terminal = Some(pty);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_ports(&mut self, cx: &mut Context<Self>) {
        if self.command.is_none() || self.probing || self.next_probe > std::time::Instant::now() {
            return;
        }
        self.probing = true;
        self.next_probe = std::time::Instant::now() + Duration::from_secs(4);
        let pid = self.pid;
        let job = cx
            .background_executor()
            .spawn(async move { kitweft_core::terminal::listening_ports(pid) });
        cx.spawn(async move |this, cx| {
            let ports = job.await;
            let _ = this.update(cx, |s, cx| {
                s.probing = false;
                if !s.running() {
                    return;
                }
                s.ports = match ports {
                    Ok(values) if values.is_empty() => "Running · no TCP listener".into(),
                    Ok(values) => format!(
                        "TCP  {}",
                        values
                            .iter()
                            .map(u16::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    Err(_) => "Running · ports unavailable".into(),
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn poll(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pty) = self.terminal.as_mut() else {
            return self.stopping;
        };
        let result = pty.read_available().and_then(|bytes| {
            if !bytes.is_empty() {
                self.output.push(&bytes);
                if self.search.read(cx).value().is_empty() {
                    self.scroll.scroll_to_item(
                        self.output.lines().len().saturating_sub(1),
                        ScrollStrategy::Bottom,
                    );
                }
                cx.notify();
                return Ok(None);
            }
            let status = pty.try_wait()?;
            if status.is_some() {
                // Output may arrive between the empty read and process exit.
                let tail = pty.read_available()?;
                self.output.push(&tail);
                if self.search.read(cx).value().is_empty() {
                    self.scroll.scroll_to_item(
                        self.output.lines().len().saturating_sub(1),
                        ScrollStrategy::Bottom,
                    );
                }
            }
            Ok(status)
        });
        self.status = match result {
            Ok(None) => {
                self.refresh_ports(cx);
                return true;
            }
            Ok(Some(status)) => {
                self.failed = !status.success();
                if self.command.is_some() {
                    cx.emit(kitweft_core::triggers::Event::ServiceExited);
                }
                if self.persistent && self.failed {
                    super::locale::tr(
                        "tmux connection failed. Check the output or open a persistent shell.",
                    )
                    .into()
                } else {
                    format!("Exited · {status}")
                }
            }
            Err(e) => {
                self.status = format!("Terminal unavailable · {e}");
                cx.notify();
                return true;
            }
        };
        self.terminal = None;
        self.guard = None;
        cx.notify();
        false
    }

    fn describe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.local_root.is_none() || !self.running() || self.input.read(cx).is_composing() {
            return;
        }
        if self.description.is_some() {
            self.description = None;
            self.status.clear();
            window.focus(&self.input.read(cx).focus_handle(cx), cx);
        } else {
            let field = cx.new(|cx| TextInput::new(cx, "Describe a command"));
            window.focus(&field.read(cx).focus_handle(cx), cx);
            self.description = Some(field);
        }
        cx.notify();
    }
    #[cfg(all(test, feature = "window-test", unix))]
    #[allow(dead_code)]
    pub(super) fn fixture_command_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |f, cx| f.set("touch should-not-run".into(), cx));
        self.describe(w, cx);
        assert!(!self.can_broadcast());
        let field = self.description.clone().unwrap();
        field.update(cx, |f, cx| f.set("검사 후 테스트해줘".into(), cx));
        self.draft_command(w, cx);
        self.send(w, cx);
        assert_eq!(self.input.read(cx).value(), "touch should-not-run");
        self.input.update(cx, |f, cx| f.set(String::new(), cx));
        self.draft_command(w, cx);
        assert_eq!(self.input.read(cx).value(), "cargo check && cargo test");
        assert!(self.description.is_none());
        self.input.update(cx, |f, cx| f.set(String::new(), cx));
        self.describe(w, cx);
        self.description
            .as_ref()
            .unwrap()
            .update(cx, |f, cx| f.set("현재 경로".into(), cx));
        self.draft_command(w, cx);
        assert_eq!(self.input.read(cx).value(), "pwd");
        assert!(self.input.focus_handle(cx).is_focused(w));
    }
    fn draft_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(root), Some(description)) = (&self.local_root, &self.description) else {
            return;
        };
        if !self.running()
            || description.read(cx).is_composing()
            || self.input.read(cx).is_composing()
        {
            return;
        }
        if !self.input.read(cx).value().is_empty() {
            self.status = super::locale::tr("Clear the command line before drafting").into();
        } else {
            match kitweft_core::workflow::terminal_draft(root, description.read(cx).value()) {
                Ok(command) if self.shell_name == "PowerShell" && command.contains(" && ") => {
                    self.status =
                        super::locale::tr("Use Workflows for multiple PowerShell steps").into();
                }
                Ok(command) => {
                    let command = if self.shell_name == "PowerShell" && command == "cd" {
                        "Get-Location".into()
                    } else {
                        command
                    };
                    self.input.update(cx, |field, cx| field.set(command, cx));
                    window.focus(&self.input.focus_handle(cx), cx);
                    self.description = None;
                    self.status = super::locale::tr(
                        "Draft only · check the shell directory and command before sending",
                    )
                    .into();
                }
                Err(error) => self.status = super::locale::tr(error).into(),
            }
        }
        cx.notify();
    }

    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.description.is_some() {
            self.status =
                super::locale::tr("Finish or cancel the command draft before sending").into();
            cx.notify();
            return;
        }
        let Some(terminal) = self.terminal.as_mut() else {
            return;
        };
        let field = self.input.read(cx);
        if field.is_composing() {
            return;
        }
        let text = field.value();
        if text.chars().any(char::is_control) || text.len() > 1023 {
            self.status =
                "Use a single command of up to 1023 bytes without control characters.".into();
        } else {
            let enter = if self.persistent { "\r" } else { "\n" };
            match terminal.write(format!("{text}{enter}").as_bytes()) {
                Ok(()) => {
                    self.input.update(cx, |i, cx| i.set(String::new(), cx));
                    self.status.clear();
                }
                Err(e) => self.status = format!("Write failed · {e}"),
            }
        }
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    pub fn send_broadcast(&mut self, text: &str, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.can_broadcast() {
            return Err("Only running interactive shells can receive a broadcast".into());
        }
        let terminal = self.terminal.as_mut().ok_or("Shell has stopped")?;
        validate_broadcast_line(text)?;
        terminal
            .write(format!("{text}\n").as_bytes())
            .map_err(|e| e.to_string())?;
        cx.notify();
        Ok(())
    }

    fn interrupt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pty) = self.terminal.as_mut() {
            self.status = pty
                .interrupt()
                .err()
                .map(|e| e.to_string())
                .unwrap_or_default();
            window.focus(&self.input.focus_handle(cx), cx);
            cx.notify();
        }
    }
}

fn validate_broadcast_line(text: &str) -> Result<(), String> {
    if text.trim().is_empty() || text.len() > 1023 || text.chars().any(char::is_control) {
        return Err(
            "Enter one nonempty line of at most 1023 bytes without control characters".into(),
        );
    }
    Ok(())
}

fn broadcast_eligible(interactive: bool, running: bool, stopping: bool) -> bool {
    interactive && running && !stopping
}

fn dimensions(window: &Window, split: bool) -> (u16, u16) {
    let viewport = window.viewport_size();
    (
        (((viewport.width / if split { 2. } else { 1. }) - px(40.)) / px(8.)).max(20.) as u16,
        ((viewport.height / px(22.)) * 0.35 - 4.).clamp(3., 20.) as u16,
    )
}

impl Render for Shell {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let protected = self.review_pane == Some(super::Pane::Vault);
        let dims = dimensions(w, self.split);
        if !protected
            && self.size != dims
            && let Some(pty) = self.terminal.as_mut()
        {
            match pty.resize(dims.0, dims.1) {
                Ok(()) => self.size = dims,
                Err(e) => self.status = e.to_string(),
            }
        }
        let lines = self.output.lines().len();
        let output = uniform_list(
            ("output", self.pid as usize),
            lines,
            cx.processor(|s, range: std::ops::Range<usize>, _, _| {
                range
                    .filter_map(|index| s.output.lines().get(index))
                    .map(|text| {
                        div()
                            .h(px(22.))
                            .px_4()
                            .text_sm()
                            .font_family(if cfg!(target_os = "macos") {
                                "Menlo"
                            } else {
                                "monospace"
                            })
                            .child(text.clone())
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .h(px(self.size.1 as f32 * 22.));
        div()
            .flex()
            .flex_col()
            .bg(rgb(0x10151c))
            .when_some(self.remote.as_ref(), |panel, target| {
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_4()
                        .py_1()
                        .child(
                            div()
                                .flex_1()
                                .text_color(rgb(0xffbc87))
                                .child(target.clone()),
                        )
                        .when(self.running(), |d| {
                            d.child(
                                button("Disconnect SSH")
                                    .on_click(cx.listener(|s, _, _, cx| s.stop(cx))),
                            )
                        }),
                )
            })
            .when(!protected, |panel| {
                panel
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .py_1()
                            .child(div().text_xs().text_color(rgb(MUTED)).child(super::locale::tr("Find output")))
                            .child(div().w(px(220.)).h(px(24.)).child(self.search.clone()))
                            .child(
                                button("Next").on_click(cx.listener(|s, _, _, cx| s.find_next(cx))),
                            ),
                    )
                    .child(output)
            })
            .when(protected, |panel| {
                panel.child(div().p_3().text_color(rgb(MUTED)).child(super::locale::tr(
                    "Protected service · terminal input and output disabled",
                )))
            })
            .when(
                self.can_analyze(),
                |d| {
                    d.child(
                        div().px_4().py_1().child(
                            button("Preview failed output")
                                .on_click(cx.listener(|s, _, _, cx| s.preview_analysis(cx))),
                        ),
                    )
                },
            )
            .when_some(self.analysis_preview.as_ref().filter(|_|self.can_analyze()), |d, excerpt| {
                d.child(
                    div()
                        .px_4()
                        .py_2()
                        .border_t_1()
                        .border_color(rgb(EDGE))
                        .child(format!(
                            "Terminal PID {} · selected failed run · local preview, nothing sent",
                            self.pid
                        ))
                        .child(
                            div()
                                .id(("analysis-preview", self.pid as usize))
                                .max_h(px(160.))
                                .overflow_y_scroll()
                                .child(excerpt.clone()),
                        )
                        .children(Diagnostic::from_excerpt(excerpt).into_iter().map(|kind|{
                            let label=match kind{
                                Diagnostic::Permission=>"Permissions",
                                Diagnostic::PortConflict=>"Processes",
                                Diagnostic::MissingCommand=>"Environment",
                                Diagnostic::MissingPath=>"Files",
                            };
                            div().flex().gap_2().child(kind.hint()).child(button(label).id(("failure-check",kind as usize)).on_click(cx.listener(move |s,_,_,cx|s.open_diagnostic(kind,cx))))
                        }))
                        .child(
                            button("Prepare editable AI draft")
                                .on_click(cx.listener(|s, _, _, cx| s.confirm_analysis(cx))),
                        )
                        .child(
                            button("Cancel preview").on_click(cx.listener(|s, _, _, cx| {
                                s.analysis_preview = None;
                                cx.notify();
                            })),
                        ),
                )
            })
            .when(!self.status.is_empty(), |d| {
                d.child(
                    div()
                        .px_4()
                        .text_sm()
                        .text_color(rgb(MUTED))
                        .child(self.status.clone()),
                )
            })
            .when(self.terminal.is_some() && self.command.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .px_4()
                        .py_2()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .child(self.command.clone().unwrap_or_default()),
                        )
                        .child(div().text_color(rgb(MINT)).child(self.summary()))
                        .child(button("Stop").on_click(cx.listener(|s, _, _, cx| s.stop(cx)))),
                )
            })
            .when(self.running() && self.persistent,|d|d.child(div().px_4().text_sm().text_color(rgb(MINT)).child(super::locale::tr("tmux · Close to detach · type exit to end the shell"))))
            .when_some(self.description.as_ref().filter(|_|self.running()),|d,field|d.child(
                div().px_4().py_1().flex().flex_col().gap_1()
                    .child(div().text_sm().text_color(rgb(MUTED)).child(super::locale::tr("Local only · try git status or Rust check then run tests")))
                    .child(div().flex().gap_2().items_center()
                        .child(div().flex_1().min_w_0().h(px(28.)).bg(rgb(0x17232b)).child(field.clone()))
                        .child(button("Draft command").on_click(cx.listener(|s,_,w,cx|s.draft_command(w,cx))))))
            )
            .when(self.running() && self.command.is_none(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_4()
                        .py_2()
                        .border_t_1()
                        .border_color(rgb(EDGE))
                        .child(div().text_color(rgb(MINT)).child("›"))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(24.))
                                .child(self.input.clone())
                                .on_action(cx.listener(|s, _: &SendLine, w, cx| s.send(w, cx)))
                                .on_action(
                                    cx.listener(|s, _: &Interrupt, w, cx| s.interrupt(w, cx)),
                                ),
                        )
                        .when(self.local_root.is_some(),|d|d.child(button(if self.description.is_some(){"Cancel"}else{"Describe a command"}).on_click(cx.listener(|s,_,w,cx|s.describe(w,cx)))))
                        .child(
                            button("Interrupt")
                                .on_click(cx.listener(|s, _, w, cx| s.interrupt(w, cx))),
                        )
                        .when(self.description.is_none(),|d|d.child(button("Send").on_click(cx.listener(|s, _, w, cx| s.send(w, cx))))),
                )
            })
    }
}

pub(super) fn retain_live_selection<T: Eq>(selected: &mut Vec<T>, live: &[T]) {
    selected.retain(|id| live.contains(id));
}

pub(super) fn split_secondary<T: Eq>(
    active: Option<usize>,
    selected: Option<&T>,
    ids: &[T],
) -> Option<usize> {
    let current = ids.get(active?)?;
    ids.iter()
        .position(|id| Some(id) == selected && id != current)
}

pub(super) fn choose_split_source(first: &str, second: &str) -> Result<bool, ()> {
    if !first.is_empty() && !second.is_empty() {
        Err(())
    } else {
        Ok(!second.is_empty())
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Shell {
    pub(super) fn fixture_diagnostic(&mut self, cx: &mut Context<Self>) {
        self.preview_analysis(cx);
        assert!(
            self.analysis_preview
                .as_ref()
                .is_some_and(|excerpt| excerpt.contains("EADDRINUSE"))
        );
        self.output.push(b"changed after preview\n");
        self.open_diagnostic(Diagnostic::PortConflict, cx);
        assert!(self.analysis_preview.is_none());
        self.review_pane = Some(super::Pane::Vault);
        assert!(!self.can_analyze());
        self.review_pane = None;
        self.preview_analysis(cx);
        self.open_diagnostic(Diagnostic::PortConflict, cx);
    }
}
#[cfg(test)]
mod broadcast_tests {
    #[test]
    fn rejects_empty_multiline_and_oversized_broadcast() {
        assert!(super::validate_broadcast_line("cargo test").is_ok());
        assert!(super::validate_broadcast_line("  ").is_err());
        assert!(super::validate_broadcast_line("echo ok\nrm -rf x").is_err());
        assert!(super::validate_broadcast_line(&"x".repeat(1024)).is_err());
    }

    #[test]
    fn retired_shell_does_not_block_remaining_selection() {
        let mut selected = vec![1, 2];
        super::retain_live_selection(&mut selected, &[1]);
        assert_eq!(selected, vec![1]);
    }

    #[test]
    fn split_never_renders_same_or_closed_tab_twice() {
        assert_eq!(super::split_secondary(Some(0), Some(&2), &[1, 2]), Some(1));
        assert_eq!(super::split_secondary(Some(1), Some(&2), &[1, 2]), None);
        assert_eq!(super::split_secondary(Some(0), Some(&2), &[1]), None);
        assert_eq!(super::split_secondary(None, Some(&2), &[1, 2]), None);
    }

    #[test]
    fn ambiguous_split_broadcast_requires_field_focus() {
        assert!(super::choose_split_source("old", "new").is_err());
        assert_eq!(super::choose_split_source("", "new"), Ok(true));
        assert_eq!(super::choose_split_source("old", ""), Ok(false));
    }

    #[test]
    fn excludes_service_stopped_and_stopping_shells() {
        assert!(super::broadcast_eligible(true, true, false));
        assert!(!super::broadcast_eligible(false, true, false));
        assert!(!super::broadcast_eligible(true, false, false));
        assert!(!super::broadcast_eligible(true, true, true));
    }
}
