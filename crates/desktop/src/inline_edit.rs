use super::*;
use kitweft_core::{
    adapters::Run,
    inline::Draft,
    policy::{self, Action},
};

pub(super) struct Edit {
    instruction: Entity<TextInput>,
    draft: Option<Draft>,
    run: Option<Run>,
    response: Option<String>,
}

impl Workspace {
    pub(super) fn open_inline(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.inline.is_some()
            || self.document.is_none()
            || self.input.read(cx).single_range().is_none()
        {
            return;
        }
        let instruction = cx.new(|cx| TextInput::new(cx, "Edit instructions"));
        w.focus(&instruction.focus_handle(cx), cx);
        self.inline = Some(Edit {
            instruction,
            draft: None,
            run: None,
            response: None,
        });
        cx.notify();
    }

    fn preview_inline(&mut self, cx: &mut Context<Self>) {
        let (Some(editor), Some(doc)) = (&mut self.inline, &self.document) else {
            return;
        };
        if editor.run.is_some() || editor.instruction.read(cx).is_composing() {
            return;
        }
        let input = self.input.read(cx);
        let Some(range) = input.single_range() else {
            return;
        };
        let (provider, model) = self.providers.read(cx).destination(cx);
        match Draft::prepare(
            doc,
            input.value(),
            range,
            provider,
            &model,
            editor.instruction.read(cx).value(),
        ) {
            Ok(plan) => {
                editor.draft = Some(plan);
                self.notice =
                    "Check the exact request and destination. Sending may incur charges.".into();
            }
            Err(e) => self.notice = e.to_string(),
        }
        cx.notify();
    }

    fn send_inline(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.inline else {
            return;
        };
        let (Some(plan), Some(doc)) = (&editor.draft, &self.document) else {
            return;
        };
        if editor.run.is_some() || editor.response.is_some() {
            return;
        }
        let input = self.input.read(cx);
        let launch = || {
            if !self
                .providers
                .read(cx)
                .matches_destination(plan.provider, &plan.model, cx)
            {
                return Err(std::io::Error::other(
                    "Provider or model changed. Preview again.",
                ));
            }
            policy::check(&self.root, Action::AgentWrite)?;
            plan.check(&self.root, doc, input.value())?;
            if input.single_range().as_ref() != Some(plan.selection()) {
                return Err(std::io::Error::other("Selection changed. Preview again."));
            }
            Run::start_model(plan.provider, &self.root, &plan.prompt, &plan.model)
        };
        match launch() {
            Ok(run) => editor.run = Some(run),
            Err(e) => {
                editor.draft = None;
                editor.response = None;
                self.notice = e.to_string();
                cx.notify();
                return;
            }
        }
        self.notice = "Waiting for the selected provider…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(80))
                    .await;
                if !this.update(cx, |s, cx| s.poll_inline(cx)).unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn poll_inline(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(editor) = &mut self.inline else {
            return false;
        };
        let (Some(run), Some(plan)) = (&mut editor.run, &editor.draft) else {
            return false;
        };
        match run.poll().and_then(|result| {
            result
                .map(|answer| plan.replacement(&answer.text))
                .transpose()
        }) {
            Ok(None) => return true,
            Ok(Some(text)) => {
                editor.response = Some(text);
                self.notice = "Review suggested text. No file was saved.".into();
            }
            Err(e) => {
                self.notice = format!("Inline request failed · {e}");
                editor.draft = None;
            }
        }
        editor.run = None;
        cx.notify();
        false
    }

    fn apply_inline(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(editor), Some(doc)) = (&self.inline, &self.document) else {
            return;
        };
        let (Some(plan), Some(replacement)) = (&editor.draft, &editor.response) else {
            return;
        };
        let check = policy::check(&self.root, Action::AgentWrite)
            .and_then(|()| plan.check(&self.root, doc, self.input.read(cx).value()));
        if let Err(e) = check {
            self.notice = e.to_string();
        } else if self.input.update(cx, |field, cx| {
            field.replace_reviewed(plan.selection(), replacement, w, cx)
        }) {
            self.inline = None;
            self.notice = "Applied to the editor · review before saving".into();
            w.focus(&self.input.focus_handle(cx), cx);
        } else {
            self.notice = "Selection changed. Preview again.".into();
        }
        cx.notify();
    }

    pub(super) fn inline_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .id("inline")
            .max_h(px(235.))
            .overflow_y_scroll()
            .p_3()
            .text_sm()
            .bg(rgb(0x17232b));
        let Some(editor) = &self.inline else {
            return panel;
        };
        let mut controls =
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(button("Cancel edit").on_click(cx.listener(|s, _, w, cx| {
                    if let Some(editor) = s.inline.as_mut()
                        && let Some(run) = editor.run.as_mut()
                        && let Err(e) = run.stop()
                    {
                        s.notice = e.to_string();
                        cx.notify();
                        return;
                    }
                    s.inline = None;
                    s.notice = "Closed inline edit. Check usage for any sent request.".into();
                    w.focus(&s.input.focus_handle(cx), cx);
                    cx.notify();
                })));
        if let Some(plan) = &editor.draft {
            controls = controls.child(format!("{}  {}", plan.provider.label(), plan.model))
                .when(editor.run.is_none(),|d|d.child(button("Edit instruction").on_click(cx.listener(|s,_,w,cx|{
                    if let Some(edit)=s.inline.as_mut() && edit.run.is_none() {
                        edit.response=None;
                        edit.draft=None;
                        w.focus(&edit.instruction.focus_handle(cx),cx);
                        s.notice="Instruction retained. Review the new selection before sending.".into();
                        cx.notify();
                    }
                }))));
            if let Some(text) = &editor.response {
                controls = controls.child(
                    button("Apply to buffer")
                        .on_click(cx.listener(|s, _, w, cx| s.apply_inline(w, cx))),
                );
                panel = panel
                    .child(controls)
                    .child(super::locale::tr("Before"))
                    .child(plan.selected().to_owned())
                    .child(super::locale::tr("After"))
                    .child(text.clone());
            } else {
                if editor.run.is_none() {
                    controls = controls.child(
                        button("Confirm send")
                            .on_click(cx.listener(|s, _, _, cx| s.send_inline(cx))),
                    );
                }
                panel = panel.child(controls).child(plan.prompt.clone());
            }
        } else {
            let (provider, model) = self.providers.read(cx).destination(cx);
            controls = controls
                .child(format!(
                    "{} {} · change in AI providers",
                    provider.label(),
                    model
                ))
                .child(
                    button("Preview request")
                        .on_click(cx.listener(|s, _, _, cx| s.preview_inline(cx))),
                );
            panel = panel
                .child(controls)
                .child(super::locale::tr(
                    "Describe an edit to the selection or an insertion at the cursor.",
                ))
                .child(
                    div()
                        .h(px(52.))
                        .bg(rgb(0x11161c))
                        .child(editor.instruction.clone()),
                );
        }
        panel
    }
}
