use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::codex::Client;
use std::{io, path::Path, time::Duration};

pub struct Agent {
    client: Option<Client>,
    draft: Entity<TextInput>,
    search: Entity<TextInput>,
    fork: Option<String>,
    error: String,
}

impl gpui::EventEmitter<kitweft_core::triggers::Event> for Agent {}
impl EventEmitter<super::memory::AnswerDraft> for Agent {}
impl Agent {
    pub fn open(root: &Path, cx: &mut App) -> Entity<Self> {
        let client = Client::open(root);
        cx.new(|cx: &mut Context<Self>| {
            let draft = cx.new(|cx| TextInput::new(cx, "Message draft"));
            let mut error = String::new();
            let client = match client {
                Ok(c) => Some(c),
                Err(e) => {
                    error = e.to_string();
                    None
                }
            };
            if client.is_some() {
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        if !this.update(cx, |s, cx| s.poll(cx)).unwrap_or(false) {
                            break;
                        }
                    }
                })
                .detach();
            }
            Self {
                client,
                draft,
                search: cx.new(|cx| TextInput::new(cx, "Search sessions")),
                fork: None,
                error,
            }
        })
    }

    pub fn awaiting_approval(&self) -> bool {
        self.client.as_ref().is_some_and(|c| c.approval.is_some())
    }
    pub fn busy(&self) -> bool {
        self.client.as_ref().is_some_and(Client::busy)
    }
    pub(super) fn running(&self) -> bool {
        self.client.as_ref().is_some_and(Client::running)
    }

    fn poll(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(c) = &mut self.client else {
            return false;
        };
        match c.poll() {
            Ok(true) => {
                if std::mem::take(&mut c.completed_turn) {
                    cx.emit(kitweft_core::triggers::Event::AgentSucceeded);
                }
                if let Some(sent) = c.accepted_prompt.take()
                    && self.draft.read(cx).value() == sent
                    && !self.draft.read(cx).is_composing()
                {
                    self.draft.update(cx, |i, cx| i.set(String::new(), cx));
                }
                cx.notify();
            }
            Ok(false) => {}
            Err(e) => {
                self.error = format!("Disconnected · {e}");
                self.client = None;
                cx.notify();
                return false;
            }
        }
        true
    }

    fn run(&mut self, op: impl FnOnce(&mut Client) -> io::Result<()>, cx: &mut Context<Self>) {
        self.fork = None;
        if let Some(c) = &mut self.client {
            self.error = op(c).err().map(|e| e.to_string()).unwrap_or_default();
            cx.notify();
        }
    }

    fn change_session(
        &mut self,
        op: impl FnOnce(&mut Client) -> io::Result<()>,
        cx: &mut Context<Self>,
    ) {
        if self.has_draft(cx) {
            self.fork = None;
            self.error =
                super::locale::tr("Finish or clear your draft before switching chats.").into();
            cx.notify();
            return;
        }
        self.run(op, cx);
    }

    fn submit(&mut self, edit: bool, cx: &mut Context<Self>) {
        let input = self.draft.read(cx);
        if input.is_composing() {
            return;
        }
        let text = input.value().to_owned();
        self.run(|c| if edit { c.work(text) } else { c.submit(text) }, cx);
    }

    fn draft_message(
        &self,
        index: usize,
        expected: &str,
        session: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = &self.client else { return };
        let Some(answer) = client.selected_answer(index, expected, session) else {
            return;
        };
        let source = session.map_or_else(|| "Codex".into(), |id| format!("Codex · {id}"));
        cx.emit(super::memory::AnswerDraft {
            source,
            text: answer.to_owned(),
        });
    }
    #[cfg(all(unix, test, feature = "window-test"))]
    #[allow(dead_code)]
    pub(super) fn fixture_handoff(&mut self, step: usize, cx: &mut Context<Self>) {
        if step == 0 {
            self.client
                .as_mut()
                .unwrap()
                .read("fixture".into())
                .unwrap();
            return;
        }
        assert_eq!(self.client.as_ref().unwrap().messages.len(), 2);
        self.draft
            .update(cx, |input, cx| input.set("unsent".into(), cx));
        self.fork = Some("fixture".into());
        self.change_session(Client::new_chat, cx);
        assert_eq!(self.saved_session().as_deref(), Some("fixture"));
        assert!(self.fork.is_none());
        self.change_session(|_| panic!("unexpected session request"), cx);
        self.reopen_saved("other".into(), cx);
        assert_eq!(self.draft.read(cx).value(), "unsent");
        assert!(!self.busy());
        self.draft
            .update(cx, |input, cx| input.set(String::new(), cx));
        self.draft_message(0, "You   private prompt", Some("fixture"), cx);
        self.draft_message(1, "Codex   선택한 답변", Some("other"), cx);
        self.draft_message(1, "Codex   선택한 답변", Some("fixture"), cx);
    }
    pub fn has_draft(&self, cx: &App) -> bool {
        let draft = self.draft.read(cx);
        draft.is_composing() || !draft.value().is_empty()
    }

    pub fn saved_session(&self) -> Option<String> {
        self.client
            .as_ref()
            .filter(|c| c.connected)
            .and_then(Client::selected)
            .map(str::to_owned)
    }
    pub fn reopen_saved(&mut self, id: String, cx: &mut Context<Self>) {
        if self
            .client
            .as_ref()
            .is_some_and(|c| c.connected && c.busy())
        {
            self.error =
                "Finish the active request or clear the draft before reopening a session.".into();
            cx.notify();
            return;
        }
        self.change_session(|c| c.reopen_saved(id), cx);
    }

    pub fn session_count(&self) -> Option<u8> {
        self.client
            .as_ref()
            .filter(|client| client.connected)
            .map(|client| u8::from(client.selected().is_some()))
    }
    pub fn disconnected(&self) -> bool {
        self.client.is_none()
    }
    #[cfg(all(unix, test, feature = "window-test"))]
    #[allow(dead_code)]
    pub(super) fn fixture_read_limit(&mut self) {
        self.client.as_mut().unwrap().usage().unwrap();
    }
    pub(super) fn quota(&self) -> Option<kitweft_core::codex::QuotaSnapshot> {
        self.client.as_ref().map(Client::quota_snapshot)
    }
}

impl Render for Agent {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x11161c))
            .text_sm()
            .child(
                div()
                    .h(px(52.))
                    .flex_none()
                    .px_4()
                    .flex()
                    .gap_3()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(EDGE))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(MINT))
                            .flex()
                            .items_center()
                            .gap_1()
                            .children(super::provider_icon::icon("Codex"))
                            .child(super::locale::tr("Codex")),
                    )
                    .child(
                        div().flex_1().truncate().text_color(rgb(MUTED)).child(
                            self.client
                                .as_ref()
                                .map_or_else(|| "Offline".to_string(), |c| c.status.clone()),
                        ),
                    )
                    .when(self.client.is_some(), |d| {
                        d.child(button("New chat").on_click(
                            cx.listener(|s, _, _, cx| s.change_session(Client::new_chat, cx)),
                        ))
                        .child(
                            button("Refresh")
                                .on_click(cx.listener(|s, _, _, cx| s.run(Client::refresh, cx))),
                        )
                        .child(
                            button("Usage")
                                .on_click(cx.listener(|s, _, _, cx| s.run(Client::usage, cx))),
                        )
                    }),
            );
        if !self.error.is_empty() {
            panel = panel.child(
                div()
                    .px_4()
                    .py_2()
                    .text_color(rgb(0xffad97))
                    .child(self.error.clone()),
            );
        }
        if let Some(c) = &self.client {
            let mut list = div()
                .id("sessions")
                .overflow_y_scroll()
                .w(px(230.))
                .flex_none()
                .p_3()
                .border_r_1()
                .border_color(rgb(EDGE))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .pb_2()
                        .child(super::locale::tr("PROJECT SESSIONS")),
                );
            list = list
                .child(
                    div()
                        .h(px(28.))
                        .bg(rgb(0x17222e))
                        .child(self.search.clone()),
                )
                .child(button("Search titles").on_click(cx.listener(|s, _, _, cx| {
                    let field = s.search.read(cx);
                    if field.is_composing() {
                        return;
                    }
                    let query = field.value().to_owned();
                    s.run(|client| client.search_sessions(&query), cx)
                })));
            if let Some(selected) = c.selected()
                && !c.busy()
            {
                let id = selected.to_owned();
                if self.fork.as_deref() == Some(selected) {
                    list = list
                        .child(super::locale::tr("Create a separate copy of this session?"))
                        .child(
                            button("Confirm fork").on_click(cx.listener(move |s, _, _, cx| {
                                if s.fork.as_ref() == Some(&id) {
                                    s.change_session(|client| client.fork_selected(&id), cx)
                                }
                            })),
                        )
                        .child(button("Cancel fork").on_click(cx.listener(|s, _, _, cx| {
                            s.fork = None;
                            cx.notify();
                        })));
                } else {
                    list = list.child(button("Fork session").on_click(cx.listener(
                        move |s, _, _, cx| {
                            s.fork = Some(id.clone());
                            cx.notify();
                        },
                    )));
                }
            }
            for (index, session) in c.sessions.iter().enumerate() {
                let id = session.id.clone();
                let label = if session.title.is_empty() {
                    id.clone()
                } else {
                    session.title.clone()
                };
                list = list.child(
                    div()
                        .id(("session", index))
                        .role(Role::Button)
                        .aria_label(label.clone())
                        .tab_index(0)
                        .focus_visible(super::keyboard_focus)
                        .cursor_pointer()
                        .p_2()
                        .rounded_md()
                        .hover(|s| s.bg(rgb(0x25313e)))
                        .when(c.selected() == Some(id.as_str()), |d| {
                            d.bg(rgb(0x203933)).text_color(rgb(MINT))
                        })
                        .child(div().truncate().child(label))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.change_session(|c| c.read(id.clone()), cx)
                        })),
                );
            }
            if !c.busy() && c.has_more_sessions(self.search.read(cx).value()) {
                list = list.child(button("Load more sessions").on_click(cx.listener(
                    |s, _, _, cx| {
                        let field = s.search.read(cx);
                        if field.is_composing() {
                            return;
                        }
                        let query = field.value().to_owned();
                        s.run(|client| client.more_sessions(&query), cx)
                    },
                )));
            }
            let mut conversation = div()
                .id("conversation")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_4();
            if c.has_older() && !c.busy() {
                conversation = conversation.child(
                    button("Load older turns")
                        .on_click(cx.listener(|s, _, _, cx| s.run(Client::read_older, cx))),
                );
            }
            if c.messages.is_empty() {
                conversation=conversation.child(div().text_lg().child(super::locale::tr("Ask about this workspace")))
                    .child(div().mt_2().text_color(rgb(MUTED)).child(super::locale::tr("Select a previous conversation or start a new one. Sending uses the local Codex account and may share project context with the model.")));
            }
            for (index, message) in c.messages.iter().enumerate() {
                let text = SharedString::from(message.clone());
                conversation = conversation.child(
                    div()
                        .mb_4()
                        .text_color(rgb(if message.starts_with("You   ") {
                            MINT
                        } else {
                            0xdde5ee
                        }))
                        .child(text.clone())
                        .when(message.starts_with("Codex   "), |row| {
                            let session = c.selected().map(str::to_owned);
                            let copy_text = text.clone();
                            let copy_session = session.clone();
                            row.child(
                                button("Copy full answer")
                                    .id(("codex-copy", index))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if let Some(client) = s.client.as_mut() {
                                            match client.answer_for_clipboard(
                                                index,
                                                &copy_text,
                                                copy_session.as_deref(),
                                            ) {
                                                Ok(answer) => {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(
                                                            answer.to_owned(),
                                                        ),
                                                    );
                                                    client.status =
                                                        super::locale::tr("Answer copied").into();
                                                }
                                                Err(error) => s.error = error.to_string(),
                                            }
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                button("Draft handoff").id(("codex-note", index)).on_click(
                                    cx.listener(move |s, _, _, cx| {
                                        s.draft_message(index, &text, session.as_deref(), cx)
                                    }),
                                ),
                            )
                        }),
                );
            }
            if !c.diff.is_empty() {
                conversation = conversation
                    .child(
                        div()
                            .text_color(rgb(MINT))
                            .child(super::locale::tr("Workspace diff")),
                    )
                    .child(div().child(c.diff.clone()));
            }
            if let Some(request) = &c.approval {
                let allow = request.clone();
                let deny = request.clone();
                panel = panel.child(
                    div()
                        .id("command-approval")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .border_1()
                        .border_color(rgb(0xf3b27c))
                        .p_3()
                        .child(super::locale::tr(
                            "Review request · commands may run outside the sandbox",
                        ))
                        .child(request.directory.display().to_string())
                        .child(request.command.escape_debug().to_string())
                        .child(request.reason.clone())
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(button("Decline").on_click(cx.listener(
                                    move |s, _, _, cx| s.run(|c| c.decide(&deny, false), cx),
                                )))
                                .child(button("Allow once").on_click(cx.listener(
                                    move |s, _, _, cx| s.run(|c| c.decide(&allow, true), cx),
                                ))),
                        ),
                );
            }
            let usage = match c.tokens {
                Some(n) => format!("{} · {n}", super::locale::tr("Session tokens")),
                None => super::locale::tr("Session tokens unavailable").to_string(),
            };
            panel = panel.child(
                div().flex().flex_1().min_h_0().child(list).child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(div().p_3().text_xs().text_color(rgb(MUTED)).child(format!(
                            "{}     |     {usage}",
                            c.quota_snapshot().format_with(super::locale::tr)
                        )))
                        .child(conversation),
                ),
            );
        }
        panel.child(
            div()
                .flex_none()
                .p_3()
                .border_t_1()
                .border_color(rgb(EDGE))
                .child(div().h(px(80.)).bg(rgb(0x17222e)).child(self.draft.clone()))
                .child(
                    div()
                        .pt_2()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().text_color(rgb(MUTED)).text_xs().child(
                            super::locale::tr("Ask reads · Edit allows workspace writes"),
                        ))
                        .child(button("Clear draft").on_click(cx.listener(|s, _, w, cx| {
                            s.draft.update(cx, |i, cx| i.revert("", w, cx))
                        })))
                        .when(self.client.as_ref().is_some_and(Client::running), |d| {
                            d.child(
                                button("Interrupt").on_click(
                                    cx.listener(|s, _, _, cx| s.run(Client::interrupt, cx)),
                                ),
                            )
                        })
                        .when(
                            self.client
                                .as_ref()
                                .is_some_and(|c| c.connected && !c.busy()),
                            |d| {
                                d.child(
                                    button("Ask")
                                        .on_click(cx.listener(|s, _, _, cx| s.submit(false, cx))),
                                )
                                .child(
                                    button("Edit project")
                                        .on_click(cx.listener(|s, _, _, cx| s.submit(true, cx))),
                                )
                            },
                        ),
                ),
        )
    }
}
