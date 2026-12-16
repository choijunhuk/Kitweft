use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::workflow::{self as core, Condition, Effect, Plan, Runner, State, Task};
use std::{path::PathBuf, time::Duration};

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Attention {
    pub approvals: usize,
    pub unresolved: usize,
    pub interrupted: usize,
}

fn summarize<'a>(
    records: &'a [(String, String, String)],
    steps: impl Iterator<Item = (&'a str, State)>,
) -> Attention {
    let mut pending = records
        .iter()
        .filter(|(_, _, state)| matches!(state.as_str(), "unknown" | "abandoned"))
        .map(|(id, _, _)| id.as_str())
        .collect::<std::collections::HashSet<_>>();
    let mut result = Attention::default();
    for (id, state) in steps {
        match state {
            State::Running => {
                pending.remove(id);
            }
            State::NeedsReconciliation | State::Abandoned => {
                pending.insert(id);
            }
            State::Paused => result.approvals += 1,
            State::Cancelled | State::Failed | State::RollbackFailed => result.interrupted += 1,
            _ => (),
        }
    }
    result.unresolved = pending.len();
    result
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn home_distinguishes_pending_approvals_from_unconfirmed_effects() {
    let entries = [
        ("deploy".into(), "deployment".into(), "unknown".into()),
        ("upload".into(), "transfer".into(), "abandoned".into()),
    ];
    assert_eq!(summarize(&entries, std::iter::empty()).unresolved, 2);
    assert_eq!(
        summarize(
            &entries,
            [
                ("deploy", State::Running),
                ("upload", State::NeedsReconciliation),
                ("approve", State::Paused),
                ("build", State::Failed),
                ("test", State::Cancelled)
            ]
            .into_iter()
        ),
        Attention {
            approvals: 1,
            unresolved: 1,
            interrupted: 2
        }
    );
}

use core::templates::Template;
struct PendingTemplate {
    epoch: u64,
    source: Option<String>,
    label: String,
    document: String,
    previous: String,
    previous_label: String,
}
fn versioned(label: &str, text: &str) -> Result<Template, String> {
    let (scope, tail) = label
        .split_once('/')
        .ok_or("Use personal/name@1, team/name@1 or community/name@1")?;
    let (name, version) = tail
        .rsplit_once('@')
        .ok_or("Provide a version, e.g. team/build@2")?;
    Template::new(
        scope,
        name,
        version.parse().map_err(|_| "Invalid version")?,
        text,
    )
}
fn display_label(key: &str) -> String {
    if let Some((scope, tail)) = key.split_once("--")
        && matches!(scope, "personal" | "team" | "community")
        && let Some((name, v)) = tail.rsplit_once("--v")
        && v.parse::<u32>().is_ok()
    {
        return format!("{scope}/{name}@{v}");
    }
    key.to_owned()
}

pub struct ReviewRecorded(pub kitweft_core::extensions::Kind);
impl EventEmitter<ReviewRecorded> for Workflow {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct HomeStep {
    epoch: u64,
    index: usize,
    id: String,
    attempt: i64,
    state: State,
}
impl HomeStep {
    pub(super) fn label(&self) -> String {
        format!(
            "{} · {}",
            self.id,
            match self.state {
                State::Paused => super::locale::tr("Awaiting approval"),
                State::NeedsReconciliation | State::Abandoned =>
                    super::locale::tr("Review outcomes"),
                State::Cancelled => super::locale::tr("Cancelled"),
                _ => super::locale::tr("Failed"),
            }
        )
    }
    pub(super) fn unresolved(&self) -> bool {
        matches!(self.state, State::NeedsReconciliation | State::Abandoned)
    }
    pub(super) fn approval(&self) -> bool {
        self.state == State::Paused
    }
}

pub struct Workflow {
    root: PathBuf,
    instruction: Entity<TextInput>,
    reconciliation: Entity<TextInput>,
    record_evidence: Entity<TextInput>,
    editor: Entity<TextInput>,
    template_name: Entity<TextInput>,
    node_id: Entity<TextInput>,
    node_command: Entity<TextInput>,
    node_needs: Entity<TextInput>,
    node_source: Option<String>,
    selected_node: Option<String>,
    pending_remove: Option<String>,
    prior_json: Option<(String, String)>,
    prior_is_draft: bool,
    templates: Vec<String>,
    pending_import: Option<PendingTemplate>,
    validated: Option<(String, Plan)>,
    runner: Option<Runner>,
    selected: Option<usize>,
    review_epoch: Option<u64>,
    status: String,
    stopping: bool,
    epoch: u64,
    runner_source: Option<String>,
    pending_rollback: Option<(String, String)>,
    pending_effect_reset: Option<String>,
    effect_records: Vec<(String, String, String)>,
    pending_record_reset: Option<String>,
}

impl Workflow {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| TextInput::new(cx, "Workflow JSON"));
        editor.update(cx, |input, cx| {
            input.set(
                "{\n  \"tasks\": [\n    {\"id\": \"check\", \"command\": \"cargo test\"}\n  ]\n}"
                    .into(),
                cx,
            )
        });
        let template_name = cx.new(|cx| TextInput::new(cx, "Template name"));
        let templates = core::templates_dir()
            .and_then(|path| core::list_templates(&path).ok())
            .unwrap_or_default();
        let (effect_records, status) = match core::effect_records(&root) {
            Ok(records) => (
                records,
                "Edit the JSON and validate it before running".into(),
            ),
            Err(error) => (
                Vec::new(),
                format!("Could not read external outcomes · {error}"),
            ),
        };
        Self {
            root,
            instruction: cx.new(|cx| TextInput::new(cx, "Workflow instructions")),
            reconciliation: cx.new(|cx| TextInput::new(cx, "Outcome evidence")),
            record_evidence: cx.new(|cx| TextInput::new(cx, "Saved outcome evidence")),
            editor,
            template_name,
            node_id: cx.new(|cx| TextInput::new(cx, "Node ID")),
            node_command: cx.new(|cx| TextInput::new(cx, "Command")),
            node_needs: cx.new(|cx| TextInput::new(cx, "Dependencies")),
            node_source: None,
            selected_node: None,
            pending_remove: None,
            prior_json: None,
            prior_is_draft: false,
            templates,
            pending_import: None,
            validated: None,
            runner: None,
            selected: None,
            review_epoch: None,
            status,
            stopping: false,
            epoch: 0,
            runner_source: None,
            pending_rollback: None,
            pending_effect_reset: None,
            effect_records,
            pending_record_reset: None,
        }
    }
    pub(super) fn home_steps(&self) -> Vec<HomeStep> {
        let Some(run) = self.runner.as_ref() else {
            return Vec::new();
        };
        let mut steps = run
            .steps
            .iter()
            .enumerate()
            .filter(|(_, step)| {
                matches!(
                    step.state,
                    State::Paused
                        | State::NeedsReconciliation
                        | State::Abandoned
                        | State::Cancelled
                        | State::Failed
                        | State::RollbackFailed
                )
            })
            .map(|(index, step)| HomeStep {
                epoch: self.epoch,
                index,
                id: step.task.id.clone(),
                attempt: step.attempt,
                state: step.state,
            })
            .collect::<Vec<_>>();
        steps.sort_by_key(|s| !s.approval());
        steps
    }
    pub(super) fn focus_home_step(&mut self, target: &HomeStep, cx: &mut Context<Self>) {
        if !self.home_steps().contains(target) {
            self.status = "Step changed. Review the current workflow.".into();
        } else if self.selected != Some(target.index)
            && (self.reconciliation.read(cx).is_composing()
                || !self.reconciliation.read(cx).value().is_empty())
        {
            self.status = "Finish the current evidence draft before changing steps.".into();
        } else if self.pending_import.is_some()
            || self.pending_rollback.is_some()
            || self.pending_effect_reset.is_some()
            || self.pending_record_reset.is_some()
        {
            self.status = "Finish the current review before changing steps.".into();
        } else {
            self.selected = Some(target.index);
            self.review_epoch = Some(target.epoch);
            self.status = target.label();
        }
        cx.notify();
    }
    pub(super) fn show_records(&mut self, cx: &mut Context<Self>) {
        self.review_epoch = None;
        self.refresh_effect_records(cx);
    }
    pub fn attention(&self) -> Attention {
        summarize(
            &self.effect_records,
            self.runner.iter().flat_map(|r| {
                r.steps
                    .iter()
                    .map(|step| (step.task.id.as_str(), step.state))
            }),
        )
    }
    pub fn busy(&self) -> bool {
        self.stopping
            || self.pending_record_reset.is_some()
            || self
                .runner
                .as_ref()
                .is_some_and(|run| run.busy() || !run.needs_reconciliation().is_empty())
    }
    fn refresh_effect_records(&mut self, cx: &mut Context<Self>) {
        match core::effect_records(&self.root) {
            Ok(records) => {
                self.effect_records = records;
                self.status = "External outcome records refreshed".into();
            }
            Err(error) => self.status = format!("Could not read external outcomes · {error}"),
        }
        cx.notify();
    }
    fn reconcile_record(&mut self, id: String, success: bool, cx: &mut Context<Self>) {
        if self.record_evidence.read(cx).is_composing() {
            return;
        }
        let evidence = self.record_evidence.read(cx).value().to_owned();
        if self
            .runner
            .as_ref()
            .is_some_and(|run| run.steps.iter().any(|step| step.task.id == id))
        {
            if self
                .runner
                .as_ref()
                .is_some_and(|run| !run.needs_reconciliation().contains(&id.as_str()))
            {
                self.status =
                    "A live workflow owns this task. Wait for it to finish before reconciling"
                        .into();
                cx.notify();
                return;
            }
            self.reconciliation
                .update(cx, |field, cx| field.set(evidence, cx));
            self.reconcile(id.clone(), success, cx);
            if self
                .runner
                .as_ref()
                .is_some_and(|run| !run.needs_reconciliation().contains(&id.as_str()))
            {
                self.record_evidence
                    .update(cx, |field, cx| field.set(String::new(), cx));
                if let Ok(records) = core::effect_records(&self.root) {
                    self.effect_records = records;
                }
            }
            return;
        }
        self.status = match core::reconcile_pending(&self.root, &id, success, &evidence) {
            Ok(()) => {
                self.record_evidence
                    .update(cx, |field, cx| field.set(String::new(), cx));
                if let Ok(records) = core::effect_records(&self.root) {
                    self.effect_records = records;
                }
                format!("Recorded independently observed outcome for {id} · No command started")
            }
            Err(error) => error,
        };
        cx.notify();
    }
    fn preview_record_reset(&mut self, id: String, cx: &mut Context<Self>) {
        self.pending_record_reset = None;
        if self.runner.as_ref().is_some_and(|run| {
            run.busy() || !run.paused().is_empty() || !run.needs_reconciliation().is_empty()
        }) {
            self.status = "Finish or cancel this run before resetting an outcome".into();
        } else if self
            .effect_records
            .iter()
            .any(|(name, _, state)| *name == id && (state == "success" || state == "failure"))
        {
            self.pending_record_reset = Some(id);
            self.status = "Review this reset. It permits a later explicit Run to execute the external command again.".into();
        }
        cx.notify();
    }
    fn confirm_record_reset(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.pending_record_reset.take() else {
            return;
        };
        if self.runner.as_ref().is_some_and(|run| {
            run.busy() || !run.paused().is_empty() || !run.needs_reconciliation().is_empty()
        }) {
            self.status = "Workflow changed · Review reset again".into();
        } else {
            self.status = match core::reset_resolved_effect(&self.root, &id) {
                Ok(()) => {
                    if let Ok(records) = core::effect_records(&self.root) {
                        self.effect_records = records;
                    }
                    self.runner = None;
                    self.runner_source = None;
                    self.validated = None;
                    self.selected = None;
                    "Outcome reset · Validate and explicitly Run for a new execution".into()
                }
                Err(error) => error,
            };
        }
        cx.notify();
    }
    fn select_node(&mut self, node: Option<Task>, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.node_source = Some(self.editor.read(cx).value().to_owned());
        self.pending_remove = None;
        self.selected_node = node.as_ref().map(|n| n.id.clone());
        let id = node.as_ref().map_or("", |n| n.id.as_str()).to_owned();
        let command = node.as_ref().map_or("", |n| n.command.as_str()).to_owned();
        let needs = node
            .as_ref()
            .map_or_else(String::new, |n| n.needs.join(", "));
        self.node_id.update(cx, |field, cx| field.set(id, cx));
        self.node_command
            .update(cx, |field, cx| field.set(command, cx));
        self.node_needs.update(cx, |field, cx| field.set(needs, cx));
        self.status = if self.selected_node.is_some() {
            "Edit the selected node"
        } else {
            "Add a node"
        }
        .into();
        cx.notify();
    }
    fn save_node(&mut self, cx: &mut Context<Self>) {
        if self.busy()
            || self.node_id.read(cx).is_composing()
            || self.node_command.read(cx).is_composing()
            || self.node_needs.read(cx).is_composing()
        {
            return;
        }
        let Some(original) = self.node_source.as_ref() else {
            return;
        };
        if self.editor.read(cx).value() != original {
            self.status = "JSON changed · Select the node again".into();
            cx.notify();
            return;
        }
        let prior = self.selected_node.as_ref().and_then(|id| {
            core::editor_nodes(original)
                .ok()?
                .into_iter()
                .find(|task| &task.id == id)
        });
        let node = Task {
            id: self.node_id.read(cx).value().trim().to_owned(),
            command: self.node_command.read(cx).value().to_owned(),
            needs: parse_needs(self.node_needs.read(cx).value()),
            on: prior.as_ref().map_or(Condition::Success, |task| task.on),
            retryable: prior.as_ref().is_some_and(|task| task.retryable),
            manual: prior.as_ref().is_some_and(|task| task.manual),
            breakpoint: prior.as_ref().is_some_and(|task| task.breakpoint),
            repeat: prior.as_ref().map_or(1, |task| task.repeat),
            repeatable: prior.as_ref().is_some_and(|task| task.repeatable),
            rollback: prior.as_ref().and_then(|task| task.rollback.clone()),
            effect: prior.map_or(Effect::Local, |task| task.effect),
        };
        let updated = match &self.selected_node {
            Some(previous) => core::edit_node(original, previous, node),
            None => core::add_node(original, node),
        };
        match updated {
            Ok(text) => {
                self.prior_is_draft = false;
                self.prior_json = Some((original.clone(), text.clone()));
                self.editor.update(cx, |field, cx| field.set(text, cx));
                self.validated = None;
                self.node_source = None;
                self.selected_node = None;
                self.status = "Node updated · Validate before running".into();
            }
            Err(error) => self.status = error,
        }
        cx.notify();
    }
    fn request_remove(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.pending_remove = self.selected_node.clone();
        self.status = "Remove this node and its incoming dependency links?".into();
        cx.notify();
    }
    fn remove_node(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let (Some(original), Some(id)) = (self.node_source.as_ref(), self.pending_remove.as_ref())
        else {
            return;
        };
        if self.editor.read(cx).value() != original {
            self.status = "JSON changed · Select the node again".into();
            cx.notify();
            return;
        }
        match core::remove_node(original, id) {
            Ok(text) => {
                self.prior_is_draft = false;
                self.prior_json = Some((original.clone(), text.clone()));
                self.editor.update(cx, |field, cx| field.set(text, cx));
                self.validated = None;
                self.node_source = None;
                self.selected_node = None;
                self.pending_remove = None;
                self.status = "Node removed · Validate before running".into();
            }
            Err(error) => self.status = error,
        }
        cx.notify();
    }
    fn draft(&mut self, cx: &mut Context<Self>) {
        if self.busy()
            || self.editor.read(cx).is_composing()
            || self.instruction.read(cx).is_composing()
        {
            return;
        }
        if self.node_source.is_some()
            || self.runner.as_ref().is_some_and(|r| !r.paused().is_empty())
        {
            self.status = "Finish the current node edit or paused run first".into();
            cx.notify();
            return;
        }
        match core::draft(&self.root, self.instruction.read(cx).value()) {
            Ok(text) => {
                let current = self.editor.read(cx).value();
                if current == text {
                    self.status = "Draft already matches the editor".into();
                    cx.notify();
                    return;
                }
                self.prior_json = Some(draft_undo(
                    self.prior_json.take(),
                    self.prior_is_draft,
                    current,
                    &text,
                ));
                self.prior_is_draft = true;
                self.editor.update(cx, |editor, cx| editor.set(text, cx));
                self.validated = None;
                self.pending_import = None;
                self.pending_rollback = None;
                self.status="Local draft · review and validate before running. Undo restores the previous JSON.".into();
            }
            Err(error) => self.status = error,
        }
        cx.notify();
    }
    fn undo_node(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some((previous, _)) = self.prior_json.as_ref() else {
            return;
        };
        if !undo_matches(&self.prior_json, self.editor.read(cx).value()) {
            self.status = "JSON changed · Undo would discard later edits".into();
            cx.notify();
            return;
        }
        let previous = previous.clone();
        self.prior_json = None;
        self.editor.update(cx, |field, cx| field.set(previous, cx));
        self.validated = None;
        self.node_source = None;
        self.selected_node = None;
        self.pending_remove = None;
        self.status = "Node edit undone · Validate before running".into();
        cx.notify();
    }
    fn node_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .id("workflow-node-editor")
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(rgb(EDGE));
        let nodes = core::editor_nodes(self.editor.read(cx).value());
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_color(rgb(MINT))
                        .child(super::locale::tr("Nodes and dependencies")),
                )
                .child(
                    button("Add node").on_click(cx.listener(|s, _, _, cx| s.select_node(None, cx))),
                )
                .when(self.prior_json.is_some(), |d| {
                    d.child(
                        button("Undo last edit")
                            .on_click(cx.listener(|s, _, _, cx| s.undo_node(cx))),
                    )
                }),
        );
        match nodes {
            Err(error) => panel = panel.child(div().text_color(rgb(0xffa097)).child(error)),
            Ok(nodes) => {
                let mut list = div()
                    .id("workflow-node-list")
                    .max_h(px(90.))
                    .overflow_y_scroll();
                for (index, node) in nodes.into_iter().enumerate() {
                    let pick = node.clone();
                    list = list.child(
                        div()
                            .id(("workflow-node", index))
                            .flex()
                            .items_center()
                            .gap_2()
                            .py_1()
                            .child(
                                div()
                                    .w(px(110.))
                                    .truncate()
                                    .text_color(rgb(MINT))
                                    .child(node.id),
                            )
                            .child(div().flex_1().truncate().child(node.command))
                            .child(
                                div()
                                    .w(px(150.))
                                    .truncate()
                                    .text_color(rgb(MUTED))
                                    .child(format!("Needs {}", node.needs.join(", "))),
                            )
                            .child(button("Edit node").on_click(cx.listener(
                                move |s, _, _, cx| s.select_node(Some(pick.clone()), cx),
                            ))),
                    );
                }
                panel = panel.child(list);
            }
        }
        if self.node_source.is_some() {
            panel = panel.child(
                div()
                    .id("workflow-node-form")
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div().w(px(115.)).child(super::locale::tr("ID")).child(
                            div()
                                .h(px(28.))
                                .bg(rgb(0x17232b))
                                .child(self.node_id.clone()),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(super::locale::tr("Command"))
                            .child(
                                div()
                                    .h(px(28.))
                                    .bg(rgb(0x17232b))
                                    .child(self.node_command.clone()),
                            ),
                    )
                    .child(
                        div()
                            .w(px(150.))
                            .child(super::locale::tr("Needs, comma separated"))
                            .child(
                                div()
                                    .h(px(28.))
                                    .bg(rgb(0x17232b))
                                    .child(self.node_needs.clone()),
                            ),
                    )
                    .child(button("Save node").on_click(cx.listener(|s, _, _, cx| s.save_node(cx))))
                    .when(self.selected_node.is_some(), |d| {
                        d.child(
                            button("Remove node")
                                .on_click(cx.listener(|s, _, _, cx| s.request_remove(cx))),
                        )
                    }),
            );
        }
        if self.pending_remove.is_some() {
            panel = panel.child(
                div()
                    .id("workflow-remove-confirm")
                    .flex()
                    .gap_2()
                    .child(
                        button("Confirm remove")
                            .on_click(cx.listener(|s, _, _, cx| s.remove_node(cx))),
                    )
                    .child(button("Keep node").on_click(cx.listener(|s, _, _, cx| {
                        s.pending_remove = None;
                        cx.notify()
                    }))),
            );
        }
        panel
    }
    fn save_template(&mut self, cx: &mut Context<Self>) {
        if self.busy()
            || self.template_name.read(cx).is_composing()
            || self.editor.read(cx).is_composing()
        {
            return;
        }
        let name = self.template_name.read(cx).value().to_owned();
        let input = self.editor.read(cx).value();
        let name = if name.contains('/') || name.contains('@') {
            match versioned(&name, input) {
                Ok(t) => t.key(),
                Err(e) => {
                    self.status = e;
                    cx.notify();
                    return;
                }
            }
        } else {
            name
        };
        self.status = match core::templates_dir()
            .ok_or_else(|| std::io::Error::other("User settings folder unavailable"))
            .and_then(|dir| core::save_template(&dir, &name, input))
        {
            Ok(()) => {
                self.templates = core::templates_dir()
                    .and_then(|dir| core::list_templates(&dir).ok())
                    .unwrap_or_default();
                format!("Saved template {name} · Nothing started")
            }
            Err(error) => format!("Template not saved · {error}"),
        };
        cx.notify();
    }
    fn replacing_blocked(&self, cx: &App) -> bool {
        self.busy()
            || self.runner.as_ref().is_some_and(|r| !r.paused().is_empty())
            || self.editor.read(cx).is_composing()
            || self.template_name.read(cx).is_composing()
    }
    fn copy_template(&mut self, cx: &mut Context<Self>) {
        if self.replacing_blocked(cx) {
            return;
        }
        let result = (|| {
            kitweft_core::policy::check(&self.root, kitweft_core::policy::Action::Transfer)
                .map_err(|e| e.to_string())?;
            versioned(
                self.template_name.read(cx).value(),
                self.editor.read(cx).value(),
            )?
            .encode()
        })();
        self.status = match result {
            Ok(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                "Copied versioned commands to the clipboard. Review before sharing.".into()
            }
            Err(e) => e,
        };
        cx.notify();
    }
    pub fn preview_recording(
        &mut self,
        document: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.replacing_blocked(cx) || self.pending_import.is_some() {
            return Err("Finish the current run or template preview first.".into());
        }
        Plan::parse(document)?;
        self.pending_import = Some(PendingTemplate {
            epoch: self.epoch,
            source: None,
            label: "personal/demo@1".into(),
            document: document.into(),
            previous: self.editor.read(cx).value().into(),
            previous_label: self.template_name.read(cx).value().into(),
        });
        self.status = "Review recorded steps. Replace the draft only when ready.".into();
        cx.notify();
        Ok(())
    }

    fn choose_template(&mut self, source: Option<String>, cx: &mut Context<Self>) {
        self.pending_import = None;
        if self.replacing_blocked(cx) {
            self.status = "Finish the active run and text composition first.".into();
            cx.notify();
            return;
        }
        let result = (|| {
            if let Some(key) = &source {
                let dir = core::templates_dir().ok_or("User settings folder unavailable")?;
                Ok::<_, String>((
                    display_label(key),
                    core::load_template(&dir, key).map_err(|e| e.to_string())?,
                ))
            } else {
                let text = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .ok_or("No template text")?;
                let t = Template::decode(&text)?;
                Ok((display_label(&t.key()), t.document))
            }
        })();
        self.status = match result {
            Ok((label, document)) => {
                self.pending_import = Some(PendingTemplate {
                    epoch: self.epoch,
                    source,
                    label,
                    document,
                    previous: self.editor.read(cx).value().to_owned(),
                    previous_label: self.template_name.read(cx).value().to_owned(),
                });
                "Review commands. Confirming replaces the editor and prior run results.".into()
            }
            Err(e) => e,
        };
        cx.notify();
    }
    fn load_template(&mut self, cx: &mut Context<Self>) {
        if self.replacing_blocked(cx) {
            return;
        }
        let Some(preview) = self.pending_import.take() else {
            return;
        };
        if preview.epoch != self.epoch
            || preview.previous != self.editor.read(cx).value()
            || preview.previous_label != self.template_name.read(cx).value()
            || preview.source.as_ref().is_some_and(|key| {
                core::templates_dir()
                    .and_then(|dir| core::load_template(&dir, key).ok())
                    .as_ref()
                    != Some(&preview.document)
            })
        {
            self.status = "Template or draft changed. Review again.".into();
            cx.notify();
            return;
        }
        self.editor
            .update(cx, |field, cx| field.set(preview.document, cx));
        self.template_name
            .update(cx, |field, cx| field.set(preview.label, cx));
        self.validated = None;
        self.runner = None;
        self.runner_source = None;
        self.selected = None;
        self.node_source = None;
        self.selected_node = None;
        self.pending_remove = None;
        self.prior_json = None;
        self.pending_rollback = None;
        self.pending_effect_reset = None;
        self.status = "Template loaded locally. Validate before running.".into();
        cx.notify();
    }
    fn validate(&mut self, cx: &mut Context<Self>) {
        if self.busy() || self.editor.read(cx).is_composing() {
            return;
        }
        let text = self.editor.read(cx).value().to_owned();
        match Plan::parse(&text) {
            Ok(plan) => {
                self.status = format!("{} tasks ready · Nothing started", plan.tasks.len());
                self.validated = Some((text, plan));
            }
            Err(error) => {
                self.status = error;
                self.validated = None;
            }
        }
        cx.notify();
    }
    fn run(&mut self, cx: &mut Context<Self>) {
        if self
            .runner
            .as_ref()
            .is_some_and(|run| !run.needs_reconciliation().is_empty())
        {
            self.status = "Reconcile the external outcome before starting another run".into();
            cx.notify();
            return;
        }
        self.pending_rollback = None;
        if self
            .runner
            .as_ref()
            .is_some_and(|run| !run.paused().is_empty())
        {
            self.status = "Resume or cancel the paused workflow first".into();
            cx.notify();
            return;
        }
        if self.busy() {
            return;
        }
        let Some((validated, plan)) = &self.validated else {
            self.status = "Validate the workflow first".into();
            cx.notify();
            return;
        };
        if self.editor.read(cx).value() != validated || self.editor.read(cx).is_composing() {
            self.status = "Workflow changed · Validate again".into();
            cx.notify();
            return;
        }
        match Runner::new(&self.root, plan.clone()) {
            Ok(mut runner) => {
                runner.tick();
                if let Ok(records) = core::effect_records(&self.root) {
                    self.effect_records = records;
                }
                self.epoch = self.epoch.wrapping_add(1);
                let epoch = self.epoch;
                self.runner_source = Some(validated.clone());
                self.runner = Some(runner);
                self.selected = Some(0);
                self.status = "Running in the selected workspace".into();
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(80))
                            .await;
                        if !this
                            .update(cx, |panel, cx| {
                                if panel.epoch != epoch {
                                    return false;
                                }
                                let Some(run) = &mut panel.runner else {
                                    return false;
                                };
                                run.tick();
                                let busy = run.busy();
                                if !busy {
                                    panel.status = if !run.needs_reconciliation().is_empty() {
                                        "External outcome needs independent reconciliation".into()
                                    } else if run.paused().is_empty() {
                                        "Workflow finished · Review every task".into()
                                    } else {
                                        "Paused · Choose a task to resume or cancel".into()
                                    };
                                }
                                cx.notify();
                                busy
                            })
                            .unwrap_or(false)
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(error) => self.status = format!("Cannot start · {error}"),
        }
        cx.notify();
    }
    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.pending_rollback = None;
        let Some(run) = self.runner.take() else {
            return;
        };
        self.epoch = self.epoch.wrapping_add(1);
        self.stopping = true;
        self.status = "Stopping owned processes…".into();
        let job = cx.background_executor().spawn(async move {
            let mut run = run;
            run.cancel();
            run
        });
        cx.spawn(async move |this, cx| {
            let run = job.await;
            let _ = this.update(cx, |panel, cx| {
                let unknown = !run.needs_reconciliation().is_empty();
                panel.runner = Some(run);
                panel.stopping = false;
                panel.status = if unknown {
                    "Stopped · External outcome needs independent reconciliation"
                } else {
                    "Cancelled"
                }
                .into();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn retry(&mut self, id: String, cx: &mut Context<Self>) {
        self.pending_rollback = None;
        if !retry_matches(&self.runner_source, self.editor.read(cx).value()) {
            self.status = "Workflow changed · Start a new run after validation".into();
            cx.notify();
            return;
        }
        let Some(run) = &mut self.runner else {
            return;
        };
        match run.retry(&id) {
            Ok(()) => {
                self.epoch = self.epoch.wrapping_add(1);
                let epoch = self.epoch;
                self.status = format!("Retrying {id} and its skipped dependents");
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(80))
                            .await;
                        if !this
                            .update(cx, |panel, cx| {
                                if panel.epoch != epoch {
                                    return false;
                                }
                                let Some(run) = &mut panel.runner else {
                                    return false;
                                };
                                run.tick();
                                let busy = run.busy();
                                if !busy {
                                    panel.status = if !run.needs_reconciliation().is_empty() {
                                        "External outcome needs independent reconciliation".into()
                                    } else if run.paused().is_empty() {
                                        "Workflow finished · Review every task".into()
                                    } else {
                                        "Paused · Choose a task to resume or cancel".into()
                                    };
                                }
                                cx.notify();
                                busy
                            })
                            .unwrap_or(false)
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(error) => self.status = error,
        }
        cx.notify();
    }
    fn resume(&mut self, id: String, cx: &mut Context<Self>) {
        if !retry_matches(&self.runner_source, self.editor.read(cx).value()) {
            self.status = "Workflow changed · Start a new run after validation".into();
            cx.notify();
            return;
        }
        let Some(run) = &mut self.runner else { return };
        match run.resume(&id) {
            Ok(()) => {
                run.tick();
                self.epoch = self.epoch.wrapping_add(1);
                let epoch = self.epoch;
                self.status = format!("Resumed {id}");
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(80))
                            .await;
                        if !this
                            .update(cx, |panel, cx| {
                                if panel.epoch != epoch {
                                    return false;
                                }
                                let Some(run) = &mut panel.runner else {
                                    return false;
                                };
                                run.tick();
                                let busy = run.busy();
                                if !busy {
                                    panel.status = if !run.needs_reconciliation().is_empty() {
                                        "External outcome needs independent reconciliation".into()
                                    } else if run.paused().is_empty() {
                                        "Workflow finished · Review every task".into()
                                    } else {
                                        "Paused · Choose a task to resume or cancel".into()
                                    };
                                }
                                cx.notify();
                                busy
                            })
                            .unwrap_or(false)
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(error) => self.status = error,
        }
        cx.notify();
    }
    fn reconcile(&mut self, id: String, success: bool, cx: &mut Context<Self>) {
        if !retry_matches(&self.runner_source, self.editor.read(cx).value())
            || self.reconciliation.read(cx).is_composing()
        {
            self.status = "Workflow changed or evidence is still composing".into();
            cx.notify();
            return;
        }
        let evidence = self.reconciliation.read(cx).value().to_owned();
        let Some(run) = &mut self.runner else { return };
        match run.reconcile(&id, success, &evidence) {
            Ok(()) => {
                if let Ok(records) = core::effect_records(&self.root) {
                    self.effect_records = records;
                }
                self.reconciliation
                    .update(cx, |field, cx| field.set(String::new(), cx));
                run.tick();
                self.epoch = self.epoch.wrapping_add(1);
                let epoch = self.epoch;
                self.status = format!("Recorded independently confirmed outcome for {id}");
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(80))
                            .await;
                        if !this
                            .update(cx, |panel, cx| {
                                if panel.epoch != epoch {
                                    return false;
                                }
                                let Some(run) = &mut panel.runner else {
                                    return false;
                                };
                                run.tick();
                                let busy = run.busy();
                                if !busy {
                                    panel.status = if !run.needs_reconciliation().is_empty() {
                                        "External outcome needs independent reconciliation".into()
                                    } else if !run.paused().is_empty() {
                                        "Paused · Review dependent step before launch".into()
                                    } else {
                                        "Workflow finished · Review every task".into()
                                    };
                                }
                                cx.notify();
                                busy
                            })
                            .unwrap_or(false)
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(error) => self.status = error,
        }
        cx.notify();
    }
    fn abandon(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(run) = &mut self.runner else { return };
        match run.abandon(&id) {
            Ok(()) => {
                if let Ok(records) = core::effect_records(&self.root) {
                    self.effect_records = records;
                }
                run.tick();
                self.status = format!("Outcome for {id} remains unknown · dependent tasks stopped");
            }
            Err(error) => self.status = error,
        }
        cx.notify();
    }
    fn preview_effect_reset(&mut self, id: String, cx: &mut Context<Self>) {
        self.pending_effect_reset = None;
        if !retry_matches(&self.runner_source, self.editor.read(cx).value()) {
            self.status = "Workflow changed · Review the original run".into();
        } else if let Some(run) = &self.runner {
            if run.busy() || !run.paused().is_empty() || !run.needs_reconciliation().is_empty() {
                self.status = "Finish or cancel this run before a new external execution".into();
            } else if let Some(step) = run.steps.iter().find(|step| step.task.id == id)
                && step.task.effect != Effect::Local
                && step.started
                && matches!(step.state, State::Passed | State::Failed)
            {
                self.pending_effect_reset = Some(id);
                self.status = "Resetting the recorded outcome will permit another explicit execution. Review before confirming.".into();
            }
        }
        cx.notify();
    }
    fn confirm_effect_reset(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.pending_effect_reset.take() else {
            return;
        };
        if !retry_matches(&self.runner_source, self.editor.read(cx).value())
            || self.editor.read(cx).is_composing()
            || self.runner.as_ref().is_none_or(|run| {
                run.busy()
                    || !run.paused().is_empty()
                    || !run.needs_reconciliation().is_empty()
                    || !run.steps.iter().any(|step| {
                        step.task.id == id
                            && step.task.effect != Effect::Local
                            && step.started
                            && matches!(step.state, State::Passed | State::Failed)
                    })
            })
        {
            self.status = "Workflow changed · Preview reset again".into();
            cx.notify();
            return;
        }
        self.status = match core::reset_resolved_effect(&self.root, &id) {
            Ok(()) => {
                self.runner = None;
                self.runner_source = None;
                self.validated = None;
                self.selected = None;
                "Outcome record reset · Validate and explicitly Run to start a new execution".into()
            }
            Err(error) => error,
        };
        cx.notify();
    }
    fn preview_rollback(&mut self, id: String, cx: &mut Context<Self>) {
        self.pending_rollback = None;
        if !retry_matches(&self.runner_source, self.editor.read(cx).value()) {
            self.status = "Workflow changed · Review the original run".into();
        } else if let Some(run) = &self.runner {
            match run.rollback_preview(&id) {
                Ok(command) => {
                    self.pending_rollback = Some((id, command.to_owned()));
                    self.status = "Review the rollback command before confirming".into();
                }
                Err(error) => self.status = error,
            }
        }
        cx.notify();
    }
    fn confirm_rollback(&mut self, cx: &mut Context<Self>) {
        let Some((id, command)) = self.pending_rollback.take() else {
            return;
        };
        if !retry_matches(&self.runner_source, self.editor.read(cx).value())
            || self.editor.read(cx).is_composing()
        {
            self.status = "Workflow changed · Preview rollback again".into();
            cx.notify();
            return;
        }
        let Some(run) = &mut self.runner else { return };
        match run.begin_rollback(&id, &command) {
            Ok(()) => {
                self.epoch = self.epoch.wrapping_add(1);
                let epoch = self.epoch;
                self.status = format!("Rolling back {id}");
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(80))
                            .await;
                        if !this
                            .update(cx, |panel, cx| {
                                if panel.epoch != epoch {
                                    return false;
                                }
                                let Some(run) = &mut panel.runner else {
                                    return false;
                                };
                                run.tick();
                                let busy = run.busy();
                                if !busy {
                                    panel.status = "Rollback finished · Review the result".into();
                                }
                                cx.notify();
                                busy
                            })
                            .unwrap_or(false)
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(error) => self.status = error,
        }
        cx.notify();
    }
}

fn draft_undo(
    prior: Option<(String, String)>,
    is_draft: bool,
    current: &str,
    next: &str,
) -> (String, String) {
    let original = match prior {
        Some((original, last)) if is_draft && last == current => original,
        _ => current.to_owned(),
    };
    (original, next.to_owned())
}

fn undo_matches(prior: &Option<(String, String)>, current: &str) -> bool {
    prior.as_ref().is_some_and(|(_, latest)| latest == current)
}
fn parse_needs(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
fn retry_matches(source: &Option<String>, current: &str) -> bool {
    source.as_deref() == Some(current)
}
fn exit_label(state: State, code: Option<i32>) -> String {
    match code {
        Some(code) => code.to_string(),
        None => match state {
            State::Failed => "unavailable or signal".into(),
            State::Skipped => "skipped".into(),
            State::Cancelled => "cancelled".into(),
            State::NeedsReconciliation => "external outcome unknown".into(),
            State::Abandoned => "unresolved, stopped".into(),
            _ => "pending".into(),
        },
    }
}

impl Workflow {
    fn editor_page(&self, header: Div, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut page = div().id("workflow-panel").size_full().flex().flex_col().text_sm().bg(rgb(0x11161c))
            .child(header)
            .child(div().flex().items_center().gap_2().px_3().child(super::locale::tr("Local draft · test then build"))
                .child(div().flex_1().h(px(30.)).bg(rgb(0x17232b)).child(self.instruction.clone()))
                .child(button("Draft workflow").on_click(cx.listener(|s,_,_,cx|s.draft(cx)))))
            .child(div().px_3().pt_3().text_color(rgb(MUTED)).child(super::locale::tr("Tasks run only after Run. Use needs to name earlier tasks. Up to three commands run together.")))
            .child(div().id("workflow-json").h(px(190.)).p_3().child(self.editor.clone()))
            .child(self.node_panel(cx))
            .child(div().id("workflow-template-tools").flex().items_center().gap_2().px_3()
                .child(div().w(px(150.)).h(px(28.)).bg(rgb(0x17232b)).child(self.template_name.clone()))
                .child(button("Save template").on_click(cx.listener(|s,_,_,cx|s.save_template(cx))))
                .child(button("Copy version").on_click(cx.listener(|s,_,_,cx|s.copy_template(cx))))
                .child(button("Preview clipboard").on_click(cx.listener(|s,_,_,cx|s.choose_template(None,cx))))
                .child(div().text_color(rgb(MUTED)).child(super::locale::tr("team/build@1 · avoid secrets"))));
        if !self.templates.is_empty() {
            let mut row = div()
                .id("workflow-template-list")
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .overflow_x_scroll();
            for (index, name) in self.templates.iter().enumerate() {
                let chosen = name.clone();
                row = row.child(
                    div()
                        .id(("template", index))
                        .flex_none()
                        .child(button("Load").on_click(cx.listener(move |s, _, _, cx| {
                            s.choose_template(Some(chosen.clone()), cx)
                        })))
                        .child(name.clone()),
                );
            }
            page = page.child(row);
        }
        let mut effects = div()
            .id("workflow-effect-records")
            .max_h(px(160.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2();
        for (index, (id, effect, state)) in self.effect_records.iter().enumerate() {
            let yes = id.clone();
            let no = id.clone();
            let reset = id.clone();
            let mut row = div()
                .id(("workflow-effect", index))
                .flex()
                .items_center()
                .gap_2()
                .child(format!("{id} · {effect} · {state}"));
            if state == "unknown" || state == "abandoned" {
                row = row
                    .child(
                        button("Observed success")
                            .id(("effect-yes", index))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.reconcile_record(yes.clone(), true, cx)
                            })),
                    )
                    .child(
                        button("Observed failure")
                            .id(("effect-no", index))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.reconcile_record(no.clone(), false, cx)
                            })),
                    );
            } else {
                row = row.child(
                    button("Review new execution")
                        .id(("effect-reset", index))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.preview_record_reset(reset.clone(), cx)
                        })),
                );
            }
            effects = effects.child(row);
        }
        page = page
            .child(
                div()
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(super::locale::tr("External outcome records"))
                    .child(
                        button("Refresh outcomes")
                            .on_click(cx.listener(|s, _, _, cx| s.refresh_effect_records(cx))),
                    ),
            )
            .when(!self.effect_records.is_empty(), |page| {
                page.child(
                    div()
                        .px_3()
                        .child(super::locale::tr(
                            "Independent evidence for a selected unknown outcome",
                        ))
                        .child(div().h(px(30.)).child(self.record_evidence.clone()))
                        .child(effects),
                )
            });
        if let Some(id) = &self.pending_record_reset {
            page = page.child(
                div()
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(format!("Permit a future new external execution for {id}"))
                    .child(
                        button("Confirm reset")
                            .on_click(cx.listener(|s, _, _, cx| s.confirm_record_reset(cx))),
                    )
                    .child(button("Keep outcome").on_click(cx.listener(|s, _, _, cx| {
                        s.pending_record_reset = None;
                        cx.notify();
                    }))),
            );
        }
        page
    }
}
impl Render for Workflow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .p_3()
            .border_b_1()
            .border_color(rgb(EDGE))
            .child(
                div()
                    .text_color(rgb(MINT))
                    .font_weight(FontWeight::BOLD)
                    .child(super::locale::tr("Workflows")),
            )
            .child(
                div()
                    .flex_1()
                    .text_color(rgb(MUTED))
                    .truncate()
                    .child(self.status.clone()),
            )
            .child(button("Validate").on_click(cx.listener(|s, _, _, cx| s.validate(cx))));
        if self
            .runner
            .as_ref()
            .is_some_and(|run| !run.needs_reconciliation().is_empty())
        {
            header = header.child(
                div()
                    .text_color(rgb(0xffa097))
                    .child(super::locale::tr("Review external outcome")),
            );
        } else if self.busy()
            || self.runner.as_ref().is_some_and(|run| {
                !run.paused().is_empty() || !run.needs_reconciliation().is_empty()
            })
        {
            header =
                header.child(button("Cancel").on_click(cx.listener(|s, _, _, cx| s.cancel(cx))));
        } else {
            header = header.child(button("Run").on_click(cx.listener(|s, _, _, cx| s.run(cx))));
        }
        let mut page = if self.review_epoch == Some(self.epoch) && self.runner.is_some() {
            div()
                .id("workflow-panel")
                .size_full()
                .flex()
                .flex_col()
                .text_sm()
                .bg(rgb(0x11161c))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .p_3()
                        .child(
                            button("Back to workflow").on_click(cx.listener(|s, _, _, cx| {
                                s.review_epoch = None;
                                cx.notify();
                            })),
                        )
                        .child(div().flex_1().truncate().child(self.status.clone())),
                )
        } else {
            self.editor_page(header, cx)
        };
        if let Some(preview) = &self.pending_import {
            page = page.child(
                div()
                    .id("template-preview")
                    .max_h(px(145.))
                    .overflow_y_scroll()
                    .px_3()
                    .child(div().child(preview.label.clone()))
                    .child(div().child(preview.document.clone())),
            );
            page = page.child(
                div()
                    .id("workflow-confirm-load")
                    .flex()
                    .gap_2()
                    .px_3()
                    .child(
                        button("Confirm replacement")
                            .on_click(cx.listener(|s, _, _, cx| s.load_template(cx))),
                    )
                    .child(button("Keep editor").on_click(cx.listener(|s, _, _, cx| {
                        s.pending_import = None;
                        s.status = "Editor kept".into();
                        cx.notify()
                    }))),
            );
        }
        if let Some((id, command)) = &self.pending_rollback {
            page = page.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .child(format!("Rollback {id} · {command}"))
                    .child(
                        button("Confirm rollback")
                            .on_click(cx.listener(|s, _, _, cx| s.confirm_rollback(cx))),
                    )
                    .child(button("Keep result").on_click(cx.listener(|s, _, _, cx| {
                        s.pending_rollback = None;
                        cx.notify();
                    }))),
            );
        }
        if let Some(id) = &self.pending_effect_reset {
            page = page.child(div().flex().items_center().gap_2().px_3().py_2()
                .child(format!("Permit a new external execution for {id} after the prior outcome was resolved"))
                .child(button("Confirm new execution").on_click(cx.listener(|s, _, _, cx| s.confirm_effect_reset(cx))))
                .child(button("Keep recorded outcome").on_click(cx.listener(|s, _, _, cx| { s.pending_effect_reset = None; cx.notify(); }))));
        }
        if let Some(run) = &self.runner {
            let mut list = div()
                .id("workflow-tasks")
                .w(px(230.))
                .flex_none()
                .border_r_1()
                .border_color(rgb(EDGE))
                .overflow_y_scroll();
            for (index, step) in run.steps.iter().enumerate() {
                let color = match step.state {
                    State::Passed => MINT,
                    State::Failed | State::RollbackFailed | State::NeedsReconciliation => 0xffa097,
                    State::Running | State::RollingBack => 0xecc37d,
                    _ => MUTED,
                };
                let label = format!("{} · {:?}", step.task.id, step.state);
                list = list.child(
                    div()
                        .id(("workflow-task", index))
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(rgb(EDGE))
                        .cursor_pointer()
                        .child(div().text_color(rgb(color)).child(label.clone()))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(
                            if step.task.needs.is_empty() {
                                "No dependencies".into()
                            } else {
                                format!("Needs {}", step.task.needs.join(", "))
                            },
                        ))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.selected = Some(index);
                            cx.notify();
                        })),
                );
            }
            let selected = self.selected.and_then(|i| run.steps.get(i));
            let mut details = div()
                .id("workflow-output")
                .flex_1()
                .min_w_0()
                .overflow_y_scroll()
                .p_3();
            if let Some(step) = selected {
                details = details
                    .child(div().text_color(rgb(MINT)).child(step.task.id.clone()))
                    .child(format!(
                        "{} · step {} · attempt {}",
                        run.activity_label(),
                        self.selected.unwrap_or_default() + 1,
                        step.attempt
                    ))
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(format!("Command · {}", step.task.command)),
                    )
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(format!("Exit · {}", exit_label(step.state, step.exit_code))),
                    );
                if let Some(command) = &step.task.rollback {
                    details = details.child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(format!("Declared rollback · {command}")),
                    );
                }
                if step.task.repeat > 1 {
                    details = details.child(div().text_color(rgb(MUTED)).child(format!(
                        "Iterations · {}/{}",
                        step.completed_iterations, step.task.repeat
                    )));
                }
                if let Some(description) = core::demonstration::action(&step.task.command) {
                    details=details.child(format!("Manual tool action · {description}. Resume to register the checkpoint, perform the action in External tools, then verify the outcome."));
                }
                if step.state == State::Paused {
                    let id = step.task.id.clone();
                    details = details
                        .child(div().text_color(rgb(MUTED)).child(if step.task.manual {
                            super::locale::tr("Manual step awaits approval")
                        } else {
                            super::locale::tr("Breakpoint before command")
                        }))
                        .child(
                            button("Resume this step")
                                .on_click(cx.listener(move |s, _, _, cx| s.resume(id.clone(), cx))),
                        );
                }
                if step.state == State::NeedsReconciliation {
                    if let Some(kind) = core::demonstration::preview_kind(step) {
                        let id = step.task.id.clone();
                        details = details.child(button("Review recorded tool").on_click(
                            cx.listener(move |s, _, _, cx| {
                                let current = s
                                    .runner
                                    .as_ref()
                                    .and_then(|run| {
                                        run.steps.iter().find(|step| step.task.id == id)
                                    })
                                    .and_then(core::demonstration::preview_kind);
                                if !s.editor.read(cx).is_composing()
                                    && retry_matches(&s.runner_source, s.editor.read(cx).value())
                                    && current.as_ref() == Some(&kind)
                                {
                                    cx.emit(ReviewRecorded(kind.clone()));
                                } else {
                                    s.status = "Workflow changed. Review the current step.".into();
                                    cx.notify();
                                }
                            }),
                        ));
                    }
                    let yes = step.task.id.clone();
                    let no = yes.clone();
                    details = details.child(div().text_color(rgb(MUTED))
                        .child(super::locale::tr("Verify the external outcome independently. Local exit status is insufficient.")))
                        .child(super::locale::tr("Independent result evidence"))
                        .child(div().h(px(30.)).child(self.reconciliation.clone()))
                        .child(button("Confirm observed success").on_click(cx.listener(move |s, _, _, cx| s.reconcile(yes.clone(), true, cx))))
                        .child(button("Confirm observed failure").on_click(cx.listener(move |s, _, _, cx| s.reconcile(no.clone(), false, cx))));
                    let id = step.task.id.clone();
                    details = details.child(
                        button("Keep unknown and stop dependents")
                            .on_click(cx.listener(move |s, _, _, cx| s.abandon(id.clone(), cx))),
                    );
                }
                if let Some(evidence) = &step.external_evidence {
                    details = details.child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(format!("User reconciliation · {evidence}")),
                    );
                }
                if step.recovered {
                    details = details.child(div().text_color(rgb(MUTED)).child(super::locale::tr(
                        "Recovered prior external outcome · command did not run in this session",
                    )));
                }
                if step.task.effect != Effect::Local
                    && step.started
                    && matches!(step.state, State::Passed | State::Failed)
                    && !self.busy()
                {
                    let id = step.task.id.clone();
                    details = details.child(button("Review new external execution").on_click(
                        cx.listener(move |s, _, _, cx| s.preview_effect_reset(id.clone(), cx)),
                    ));
                }
                if matches!(step.state, State::Failed | State::Cancelled)
                    && step.task.retryable
                    && !self.busy()
                {
                    let id = step.task.id.clone();
                    details = details.child(
                        button("Retry failed task")
                            .on_click(cx.listener(move |s, _, _, cx| s.retry(id.clone(), cx))),
                    );
                }
                if step.state == State::Passed && step.task.rollback.is_some() && !self.busy() {
                    let id = step.task.id.clone();
                    details = details.child(button("Preview rollback").on_click(
                        cx.listener(move |s, _, _, cx| s.preview_rollback(id.clone(), cx)),
                    ));
                }
                for line in step.log.lines() {
                    details = details.child(div().font_family("Menlo").child(line.clone()));
                }
            }
            page = page.child(div().flex().flex_1().min_h_0().child(list).child(details));
        } else if let Some((_, plan)) = &self.validated {
            let mut list = div()
                .id("workflow-preview")
                .p_3()
                .overflow_y_scroll()
                .flex_1();
            for task in &plan.tasks {
                list = list.child(div().mb_2().child(task.id.clone()).child(
                    div().text_color(rgb(MUTED)).child(format!(
                        "{} · needs {}",
                        task.command,
                        task.needs.join(", ")
                    )),
                ));
            }
            page = page.child(list);
        }
        page
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Workflow {
    pub(super) fn fixture_home(&mut self, step: u8) {
        match step {
            0 => {
                let plan=Plan::parse(r#"{"tasks":[{"id":"build","command":"echo blocked > unexpected","manual":true},{"id":"approve","command":"echo forbidden > unexpected","manual":true}]}"#).unwrap();
                let mut run = Runner::new(&self.root, plan).unwrap();
                run.tick();
                assert_eq!(run.steps[1].state, State::Paused);
                run.steps[0].state = State::Failed;
                run.steps[0].log.push(b"fixture: failed build\n");
                self.runner = Some(run);
                self.selected = Some(0);
                self.epoch += 1;
            }
            1 => {
                assert_eq!(self.selected, Some(1));
                assert_eq!(self.runner.as_ref().unwrap().steps[1].state, State::Paused);
                self.epoch += 1;
            }
            2 => {
                assert_eq!(self.selected, Some(1));
                assert!(self.status.contains("changed"));
            }
            3 => {
                assert_eq!(self.selected, Some(0));
                assert_eq!(self.review_epoch, Some(self.epoch));
                assert!(!self.root.join("unexpected").exists());
            }
            _ => unreachable!(),
        }
    }
}
#[cfg(test)]
mod tests {
    #[::core::prelude::v1::test]
    fn consecutive_drafts_keep_the_original_and_respect_manual_edits() {
        use super::draft_undo;
        let prior = Some(draft_undo(None, false, "original", "first"));
        assert_eq!(
            draft_undo(prior.clone(), true, "first", "second").0,
            "original"
        );
        assert_eq!(
            draft_undo(prior.clone(), true, "edited", "second").0,
            "edited"
        );
        assert_eq!(draft_undo(prior, false, "first", "second").0, "first");
    }

    #[::core::prelude::v1::test]
    fn changed_commands_cannot_retry_previous_run() {
        use super::{exit_label, parse_needs, retry_matches, undo_matches};
        use kitweft_core::workflow::State;
        assert_eq!(parse_needs("build, test ,"), ["build", "test"]);
        let prior = Some(("before".into(), "after".into()));
        assert!(undo_matches(&prior, "after"));
        assert!(!undo_matches(&prior, "user made a later edit"));
        let old = Some(r#"{"tasks":[{"id":"old","command":"exit 1"}]}"#.into());
        assert!(retry_matches(&old, old.as_deref().unwrap()));
        assert!(!retry_matches(
            &old,
            r#"{"tasks":[{"id":"new","command":"true"}]}"#
        ));
        assert_eq!(exit_label(State::Failed, None), "unavailable or signal");
        assert_eq!(exit_label(State::Cancelled, None), "cancelled");
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn versioned_template_labels_round_trip() {
    let text = r#"{"tasks":[{"id":"one","command":"echo hello"}]}"#;
    for label in ["personal/test@1", "team/test@2", "community/test@4"] {
        assert_eq!(display_label(&versioned(label, text).unwrap().key()), label);
    }
    assert_eq!(display_label("my-check"), "my-check");
    assert!(versioned("team/build@0", text).is_err());
}
