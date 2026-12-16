use super::{MINT, MUTED, Pane, Workspace, button, locale::tr};
use gpui::{prelude::*, *};
use kitweft_core::session::{self, DomainReturn, ReturnStatus};

fn row(label: &'static str, domain: DomainReturn) -> String {
    let status = match domain.status {
        ReturnStatus::Available => "Available now",
        ReturnStatus::NeedsReview => "Review saved count",
        ReturnStatus::Unavailable if domain.count == Some(0) => "None saved",
        ReturnStatus::Unavailable => "Saved files unavailable",
        ReturnStatus::NotRecorded => "Not recorded",
    };
    let count = domain.count.map_or_else(String::new, |n| format!(" · {n}"));
    format!("{}{count} · {}", tr(label), tr(status))
}

impl Workspace {
    pub(super) fn scan_supervisors(&mut self, cx: &mut Context<Self>) {
        self.supervisors = None;
        self.return_history = Ok(Vec::new());
        let root = self.root.clone();
        let owner = self.service_profiles.entity_id();
        let job = cx.background_executor().spawn(async move {
            let runs = kitweft_core::supervisor::discover(&root).map_err(|e| e.to_string());
            let history = session::return_file(&root)
                .and_then(|file| session::history::recent(&file, &root))
                .map_err(|e| e.to_string());
            (runs, history)
        });
        self.supervisor_scan = Some(cx.spawn(async move |this, cx| {
            let (result, history) = job.await;
            let _ = this.update(cx, |s, cx| {
                if s.service_profiles.entity_id() == owner {
                    s.supervisors = Some(result);
                    s.return_history = history;
                    cx.notify();
                }
            });
        }));
    }
    fn current_return(
        &mut self,
        expected: &session::ReturnSummary,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.recovery.as_ref().ok() != Some(expected)
            || session::return_file(&self.root)
                .and_then(|file| session::checked_return(&file, &self.root, expected))
                .is_err()
        {
            self.notice = tr("Saved session changed. Reload the summary.").into();
            cx.notify();
            return false;
        }
        true
    }

    fn open_sessions(&mut self, cx: &mut Context<Self>) {
        if !self.show_agent {
            self.toggle_agent(cx);
        }
    }
    pub(super) fn resume_shell(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if let Some(i) = self
            .shells
            .iter()
            .position(|tab| tab.entity_id() == id && tab.read(cx).running())
        {
            self.show_agent = false;
            self.active_shell = Some(i);
            self.show_services = false;
            self.sync_shell_split(cx);
        } else {
            self.notice = tr("Session ended. No command was run.").into();
        }
        cx.notify();
    }
    pub(super) fn reopen_tabs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.pane != Pane::Files {
            self.show_tool(Pane::Files, cx);
        }
        if self.pane == Pane::Files && self.can_leave(cx) {
            self.restore_tabs(w, cx);
        }
    }
    pub(super) fn reload_return(&mut self, cx: &mut Context<Self>) {
        self.scan_supervisors(cx);
        self.recovery = session::return_file(&self.root)
            .and_then(|file| session::read_return(&file, &self.root))
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    tr("No saved summary. Choose Remember to save one.").into()
                } else {
                    e.to_string()
                }
            });
        cx.notify();
    }

    pub(super) fn return_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .id("workspace-return")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .text_sm()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_lg()
                            .text_color(rgb(MINT))
                            .child(tr("Workspace return")),
                    )
                    .child(
                        button("Reload summary")
                            .on_click(cx.listener(|s, _, _, cx| s.reload_return(cx))),
                    ),
            )
            .child(div().text_color(rgb(MUTED)).child(tr(
                "Saved counts are historical. Commands are never replayed.",
            )));
        match &self.recovery {
            Ok(summary) => {
                for (label, domain) in [
                    ("Saved editor tabs", summary.editor_tabs),
                    ("Services", summary.services),
                    ("Terminals", summary.terminals),
                    ("AI sessions", summary.ai_sessions),
                    ("External tools", summary.external_tools),
                ] {
                    panel = panel.child(row(label, domain));
                }
                if summary.terminals.count.is_some_and(|n| n > 0) {
                    panel=panel.child(div().text_color(rgb(MUTED)).child(tr("Only live terminals in this window can be selected. Exited shells cannot be reattached.")));
                }
                if let Some(key) = summary.tool_selection {
                    let expected = summary.clone();
                    panel = panel.child(div().child(button("Review saved tool").on_click(
                        cx.listener(move |s, _, _, cx| {
                            if !s.current_return(&expected, cx) {
                                return;
                            }
                            s.show_tool(Pane::Extensions, cx);
                            if s.pane == Pane::Extensions {
                                s.notice = match s
                                    .extensions
                                    .update(cx, |p, cx| p.restore_selection(key, cx))
                                {
                                    Ok(()) => {
                                        tr("Selection restored. Nothing was launched.").into()
                                    }
                                    Err(error) => error,
                                };
                                cx.notify();
                            }
                        }),
                    )));
                }
                if let Some(id) = summary.codex_session.clone() {
                    let expected = summary.clone();
                    panel = panel.child(div().child(
                        button("Read saved Codex conversation").on_click(cx.listener(
                            move |s, _, _, cx| {
                                if !s.current_return(&expected, cx) {
                                    return;
                                }
                                s.open_sessions(cx);
                                if let Some(agent) = &s.agent {
                                    agent.update(cx, |a, cx| a.reopen_saved(id.clone(), cx));
                                }
                            },
                        )),
                    ));
                }
            }
            Err(message) => panel = panel.child(message.clone()),
        }
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(button("Restore tabs").on_click(cx.listener(|s, _, w, cx| {
                    s.reopen_tabs(w, cx);
                })))
                .child(
                    button("Service profiles")
                        .on_click(cx.listener(|s, _, _, cx| s.show_tool(Pane::Profiles, cx))),
                )
                .child(
                    button("Open Codex sessions")
                        .on_click(cx.listener(|s, _, _, cx| s.open_sessions(cx))),
                )
                .child(
                    button("Extensions")
                        .on_click(cx.listener(|s, _, _, cx| s.show_tool(Pane::Extensions, cx))),
                ),
        );
        panel = panel.child(
            div()
                .text_color(rgb(MINT))
                .child(tr("Background services at last check")),
        );
        match &self.supervisors {
            None => panel = panel.child(tr("Checking background services…")),
            Some(Err(e)) => panel = panel.child(e.clone()),
            Some(Ok(inventory)) => {
                if inventory.runs.is_empty() {
                    panel = panel.child(tr("No background runs found."));
                }
                if inventory.invalid_profiles > 0 {
                    panel = panel.child(format!(
                        "{} · {}",
                        tr("Unreadable service profiles"),
                        inventory.invalid_profiles
                    ));
                }
                if inventory.invalid > 0 {
                    panel = panel.child(format!(
                        "{} · {}",
                        tr("Unreadable records"),
                        inventory.invalid
                    ));
                }
                for (index, (state, names)) in inventory.runs.iter().enumerate() {
                    let status = if !state.running {
                        "Previous run · lock released"
                    } else if !state.heartbeat_fresh {
                        "No recent supervisor response"
                    } else {
                        "Supervisor responding · readiness unknown"
                    };
                    let name = if names.is_empty() {
                        tr("No matching service profile").to_owned()
                    } else {
                        names.join(", ")
                    };
                    let mut line = div().flex().flex_wrap().gap_2().child(format!(
                        "{name} · PID {} · {}",
                        state.pid,
                        tr(status)
                    ));
                    if names.len() > 1 {
                        line = line.child(tr(
                            "Multiple matching profiles · choose in Service profiles",
                        ));
                    }
                    if state.heartbeat_fresh
                        && let [profile] = names.as_slice()
                    {
                        let name = profile.clone();
                        let id = state.id.clone();
                        line = line.child(
                            button("Review background service")
                                .id(("review-background", index))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.show_tool(Pane::Profiles, cx);
                                    if s.pane == Pane::Profiles
                                        && let Err(error) =
                                            s.service_profiles.update(cx, |p, cx| {
                                                p.recover_supervisor(&name, &id, cx)
                                            })
                                    {
                                        s.notice = error.to_string();
                                        cx.notify();
                                    }
                                })),
                        );
                    }
                    panel = panel.child(line);
                }
            }
        }
        match &self.return_history {
            Err(e) => panel = panel.child(format!("{} · {e}", tr("Session history unavailable"))),
            Ok(rows) if !rows.is_empty() => {
                panel = panel.child(
                    div()
                        .text_color(rgb(MINT))
                        .child(tr("Recent workspace saves · counts only")),
                );
                let labels = [
                    "Saved editor tabs",
                    "Services",
                    "Terminals",
                    "AI sessions",
                    "External tools",
                ];
                for entry in rows {
                    let summary = labels
                        .iter()
                        .zip(entry.counts)
                        .map(|(label, count)| {
                            format!(
                                "{} {}",
                                tr(label),
                                count.map_or_else(|| "—".to_owned(), |n| n.to_string())
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" · ");
                    panel = panel.child(format!("{} · {summary}", entry.utc));
                }
            }
            _ => (),
        }
        panel = panel.child(div().text_color(rgb(MINT)).child(tr("Live sessions")));
        let mut any = false;
        for (index, tab) in self.shells.iter().enumerate() {
            let shell = tab.read(cx);
            if !shell.running() {
                continue;
            }
            any = true;
            let id = tab.entity_id();
            let kind = if shell.command.is_some() {
                "Services"
            } else {
                "Terminals"
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(format!("{} · {}", tr(kind), index + 1))
                    .child(button("Show session").id(("resume-shell", index)).on_click(
                        cx.listener(move |s, _, _, cx| {
                            s.resume_shell(id, cx);
                        }),
                    )),
            );
        }
        if !any {
            panel = panel.child(
                div()
                    .text_color(rgb(MUTED))
                    .child(tr("No live sessions in this window.")),
            );
        }
        #[cfg(unix)]
        let panel = panel
            .child(div().text_sm().text_color(rgb(MUTED)).child(tr(
                "Optional tmux · one shell per project · keeps running after Kitweft closes",
            )))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button("Open persistent shell")
                            .on_click(cx.listener(|s, _, w, cx| s.persistent_shell(false, w, cx))),
                    )
                    .child(
                        button("Reconnect persistent shell")
                            .on_click(cx.listener(|s, _, w, cx| s.persistent_shell(true, w, cx))),
                    ),
            );
        panel.child(
            div().child(
                button("Start shell").on_click(cx.listener(|s, _, w, cx| s.open_shell(w, cx))),
            ),
        )
    }
}
