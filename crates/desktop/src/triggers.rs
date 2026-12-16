use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::{
    triggers::{self as core, Kind, Rule},
    workflow,
};
use std::{path::PathBuf, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Event(core::Event),
    Interval,
    File,
    Git,
}

pub struct Triggers {
    manager: Option<core::Triggers>,
    rule_id: Entity<TextInput>,
    template: Entity<TextInput>,
    interval: Entity<TextInput>,
    file: Entity<TextInput>,
    templates: Vec<String>,
    kind: Choice,
    selected: Option<String>,
    status: String,
    polling: bool,
}
impl Triggers {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let dir = workflow::templates_dir();
        let templates = dir
            .as_ref()
            .and_then(|path| workflow::list_templates(path).ok())
            .unwrap_or_default();
        let manager = dir
            .as_ref()
            .and_then(|path| core::Triggers::new(&root, path).ok());
        let interval = cx.new(|cx| TextInput::new(cx, "Interval"));
        interval.update(cx, |field, cx| field.set("60".into(), cx));
        Self {
            manager,
            rule_id: cx.new(|cx| TextInput::new(cx, "Rule ID")),
            template: cx.new(|cx| TextInput::new(cx, "Template")),
            interval,
            file: cx.new(|cx| TextInput::new(cx, "Project-relative file")),
            templates,
            kind: Choice::Interval,
            selected: None,
            status: "Add a rule, then arm it. Loading never runs a command.".into(),
            polling: false,
        }
    }
    pub fn watch<T: EventEmitter<core::Event> + 'static>(
        panel: &Entity<Self>,
        source: &Entity<T>,
        cx: &mut App,
    ) {
        panel.update(cx, |_, cx| {
            cx.subscribe(source, |panel, _, event: &core::Event, _| {
                if let Some(manager) = &mut panel.manager {
                    manager.signal(*event);
                }
            })
            .detach();
        });
    }
    pub fn busy(&self) -> bool {
        self.manager.as_ref().is_some_and(core::Triggers::busy)
    }
    fn add_rule(&mut self, cx: &mut Context<Self>) {
        if [
            self.rule_id.read(cx).is_composing(),
            self.template.read(cx).is_composing(),
            self.interval.read(cx).is_composing(),
            self.file.read(cx).is_composing(),
        ]
        .into_iter()
        .any(|v| v)
        {
            return;
        }
        let id = self.rule_id.read(cx).value().trim().to_owned();
        let template = self.template.read(cx).value().trim().to_owned();
        let kind = match self.kind {
            Choice::Interval => match self.interval.read(cx).value().trim().parse::<u64>() {
                Ok(seconds) => Kind::Interval(Duration::from_secs(seconds)),
                Err(_) => {
                    self.status = "Enter interval seconds".into();
                    cx.notify();
                    return;
                }
            },
            Choice::File => Kind::File(self.file.read(cx).value().trim().into()),
            Choice::Git => Kind::GitHead,
            Choice::Event(e) => Kind::Event(e),
        };
        self.status = match &mut self.manager {
            Some(manager) => manager
                .add(Rule { id, template, kind })
                .map(|_| "Rule added · Arm when ready".to_string())
                .unwrap_or_else(|e| e),
            None => "User template folder unavailable".into(),
        };
        cx.notify();
    }
    fn arm(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(manager) = &mut self.manager else {
            return;
        };
        self.status = manager
            .arm(&id)
            .map(|_| format!("Armed {id} · Waiting for next event"))
            .unwrap_or_else(|e| e);
        if manager.busy() && !self.polling {
            self.polling = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    if !this
                        .update(cx, |panel, cx| {
                            let active = panel.manager.as_mut().is_some_and(|manager| {
                                manager.tick();
                                manager.busy()
                            });
                            if !active {
                                panel.polling = false
                            }
                            cx.notify();
                            active
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }
    fn pause(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(manager) = &mut self.manager else {
            return;
        };
        self.status = manager
            .pause(&id)
            .map(|_| format!("Paused {id}"))
            .unwrap_or_else(|e| e);
        cx.notify();
    }
    fn refresh_templates(&mut self, cx: &mut Context<Self>) {
        self.templates = workflow::templates_dir()
            .and_then(|dir| workflow::list_templates(&dir).ok())
            .unwrap_or_default();
        self.status = format!("{} saved templates", self.templates.len());
        cx.notify();
    }
}
impl Render for Triggers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page=div().id("triggers").size_full().flex().flex_col().p_4().gap_3().text_sm().bg(rgb(0x11161c))
            .child(div().text_color(rgb(MINT)).font_weight(FontWeight::BOLD).child(super::locale::tr("Local triggers")))
            .child(div().text_color(rgb(MUTED)).child(super::locale::tr("Commands use the reviewed template snapshot. Arm explicitly to watch for future changes.")))
            .child(div().text_color(rgb(MUTED)).child(self.status.clone()));
        let mut choices = div().id("trigger-kinds").flex().gap_2();
        for (kind, name) in [
            (Choice::Interval, "Interval"),
            (Choice::File, "File change"),
            (Choice::Git, "Git HEAD"),
            (Choice::Event(core::Event::ServiceExited), "Service exited"),
            (Choice::Event(core::Event::AgentSucceeded), "AI succeeded"),
        ] {
            choices = choices.child(
                button(name)
                    .when(kind == self.kind, |d| d.text_color(rgb(MINT)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.kind = kind;
                        cx.notify()
                    })),
            );
        }
        page = page.child(choices);
        let field = |label: &'static str, input: Entity<TextInput>| {
            div()
                .flex_1()
                .min_w_0()
                .child(label)
                .child(div().h(px(30.)).bg(rgb(0x17232b)).child(input))
        };
        page = page.child(
            div()
                .id("trigger-form")
                .flex()
                .gap_2()
                .child(field("Rule ID", self.rule_id.clone()))
                .child(field("Template", self.template.clone()))
                .when(self.kind == Choice::Interval, |d| {
                    d.child(field("Seconds 5–86400", self.interval.clone()))
                })
                .when(self.kind == Choice::File, |d| {
                    d.child(field("File in workspace", self.file.clone()))
                })
                .child(button("Add rule").on_click(cx.listener(|s, _, _, cx| s.add_rule(cx)))),
        );
        let mut templates = div()
            .id("trigger-templates")
            .flex()
            .gap_2()
            .items_center()
            .overflow_x_scroll()
            .child(
                button("Refresh templates")
                    .on_click(cx.listener(|s, _, _, cx| s.refresh_templates(cx))),
            );
        for (index, name) in self.templates.iter().enumerate() {
            let name = name.clone();
            let selected = name.clone();
            templates = templates.child(
                div()
                    .id(("trigger-template", index))
                    .flex_none()
                    .child(button("Use").on_click(cx.listener(move |s, _, _, cx| {
                        s.template
                            .update(cx, |field, cx| field.set(selected.clone(), cx))
                    })))
                    .child(name.clone()),
            );
        }
        page = page.child(templates);
        if let Some(manager) = &self.manager {
            let mut list = div()
                .id("trigger-rules")
                .max_h(px(195.))
                .overflow_y_scroll();
            for (index, watch) in manager.rules.iter().enumerate() {
                let id = watch.rule.id.clone();
                let arm = id.clone();
                let pause = id.clone();
                let select = id.clone();
                let label = match &watch.rule.kind {
                    Kind::Interval(time) => format!("every {}s", time.as_secs()),
                    Kind::File(path) => format!("file {}", path.display()),
                    Kind::GitHead => "Git HEAD".into(),
                    Kind::Event(core::Event::ServiceExited) => "Service exited".into(),
                    Kind::Event(core::Event::AgentSucceeded) => "AI succeeded".into(),
                };
                list =
                    list.child(
                        div()
                            .id(("trigger-rule", index))
                            .flex()
                            .items_center()
                            .gap_2()
                            .border_b_1()
                            .border_color(rgb(EDGE))
                            .py_2()
                            .child(
                                div()
                                    .w(px(125.))
                                    .text_color(rgb(if watch.active { MINT } else { MUTED }))
                                    .child(id),
                            )
                            .child(div().w(px(175.)).truncate().child(label))
                            .child(div().flex_1().truncate().child(format!(
                                "{} · {} runs{}",
                                watch.status,
                                watch.runs,
                                if watch.pending {
                                    " · event queued"
                                } else {
                                    ""
                                }
                            )))
                            .child(button("Logs").on_click(cx.listener(move |s, _, _, cx| {
                                s.selected = Some(select.clone());
                                cx.notify()
                            })))
                            .when(!watch.active, |d| {
                                d.child(button("Arm").on_click(
                                    cx.listener(move |s, _, _, cx| s.arm(arm.clone(), cx)),
                                ))
                            })
                            .when(watch.active, |d| {
                                d.child(button("Pause").on_click(
                                    cx.listener(move |s, _, _, cx| s.pause(pause.clone(), cx)),
                                ))
                            }),
                    );
            }
            page = page.child(list);
            if let Some(watch) = self
                .selected
                .as_ref()
                .and_then(|id| manager.rules.iter().find(|watch| watch.rule.id == *id))
            {
                let mut logs = div()
                    .id("trigger-logs")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .bg(rgb(0x151c23))
                    .p_3()
                    .child(
                        div()
                            .text_color(rgb(MINT))
                            .child(format!("{} · {}", watch.rule.id, watch.rule.template)),
                    );
                for line in watch.history() {
                    logs = logs.child(div().text_color(rgb(MUTED)).child(line.clone()));
                }
                for line in &watch.last {
                    logs = logs.child(div().font_family("Menlo").child(line.clone()));
                }
                page = page.child(logs);
            }
        }
        page
    }
}
