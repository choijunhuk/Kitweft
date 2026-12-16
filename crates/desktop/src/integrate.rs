use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::{
    git_actions,
    integrate::{self as core, Preview, TestResult},
};
use std::path::{Path, PathBuf};

pub(super) fn record_test(
    root: &Path,
    tree: &str,
    exit: Option<i32>,
    timed_out: bool,
    verified: bool,
    local_id: &str,
) -> String {
    use kitweft_core::usage::{Ledger, project_id};
    Ledger::local()
        .and_then(|db| db.record_test(project_id(root), tree, exit, timed_out, verified))
        .unwrap_or_else(|_| format!("{local_id} · activity not saved"))
}

pub struct Integration {
    root: PathBuf,
    input: Entity<TextInput>,
    order: Entity<TextInput>,
    branches: Vec<String>,
    preview: Option<Preview>,
    result: Option<TestResult>,
    tested_command: Option<String>,
    candidate: Option<core::MergeCandidate>,
    ordered_preview: Option<core::OrderedPreview>,
    ordered_result: Option<core::OrderedTest>,
    status: String,
    busy: bool,
}

enum Action {
    Branches,
    Preview(String),
    Run(Preview, String),
    Review(Preview, TestResult),
    Stage(core::MergeCandidate),
    OrderedPreview(Vec<String>),
    OrderedRun(core::OrderedPreview, String),
    OrderedReview(core::OrderedTest),
}

impl Integration {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx, "Test command"));
        let order = cx.new(|cx| TextInput::new(cx, "Ordered branches, comma-separated"));
        for field in [&input, &order] {
            cx.observe(field, |_, _, cx| cx.notify()).detach();
        }
        Self {
            root,
            input,
            order,
            branches: Vec::new(),
            preview: None,
            result: None,
            tested_command: None,
            candidate: None,
            ordered_preview: None,
            ordered_result: None,
            status: "Choose a local branch to preview".into(),
            busy: false,
        }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    fn request(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.candidate = None;
        if let Action::Run(_, command) | Action::OrderedRun(_, command) = &action {
            self.tested_command = Some(command.clone());
            self.result = None;
            self.ordered_result = None;
        }
        self.busy = true;
        self.status = "Checking isolated integration…".into();
        let root = self.root.clone();
        let job = cx.background_executor().spawn(async move {
            match action {
                Action::Review(plan, test) => core::review_merge(&root, &plan, &test)
                    .map(|candidate| Reply::Review(candidate, test)),
                Action::Stage(candidate) => {
                    core::stage_reviewed_merge(&root, &candidate).map(Reply::Staged)
                }
                Action::Branches => {
                    git_actions::branches(&root).map(|branches| Reply::Branches(branches.local))
                }
                Action::Preview(branch) => core::preview(&root, &branch).map(Reply::Preview),
                Action::Run(preview, command) => {
                    core::run_test(&root, &preview, &command).map(|mut test| {
                        test.run_id = record_test(
                            &root,
                            &test.merged_tree,
                            test.exit_code,
                            test.timed_out,
                            test.verified_at_finish,
                            &test.run_id,
                        );
                        Reply::Run(test)
                    })
                }
                Action::OrderedPreview(branches) => {
                    core::preview_ordered(&root, &branches).map(Reply::OrderedPreview)
                }
                Action::OrderedRun(plan, command) => core::test_ordered(&root, &plan, &command)
                    .map(|mut test| {
                        let run = &mut test.run;
                        run.run_id = record_test(
                            &root,
                            run.tree_id(),
                            run.exit_code,
                            run.timed_out,
                            run.verified_at_finish,
                            &run.run_id,
                        );
                        Reply::OrderedRun(test)
                    }),
                Action::OrderedReview(test) => core::review_ordered_next(&root, &test)
                    .map(|candidate| Reply::OrderedReview(candidate, test)),
            }
        });
        cx.spawn(async move |this, cx| {
            let reply = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match reply {
                    Ok(Reply::Review(candidate,test))=>{
                        panel.candidate=Some(candidate);
                        panel.result=Some(test);
                        panel.status="Review the merge below. Staging will change the selected working tree.".into();
                    }
                    Ok(Reply::Staged(message))=>{
                        panel.result=None;
                        panel.preview=None;
                        panel.ordered_preview=None;panel.ordered_result=None;
                        panel.status=message;
                    }
                    Ok(Reply::Branches(branches)) => {
                        panel.branches = branches;
                        panel.status = "Choose a branch".into();
                    }
                    Ok(Reply::Preview(preview)) => {
                        panel.ordered_preview=None;panel.ordered_result=None;
                        panel.status = if preview.merged_tree.is_some() {
                            "Compatible · Select an explicit test command".into()
                        } else {
                            "Conflict · Resolve branch changes before testing".into()
                        };
                        panel.preview = Some(preview);
                        panel.result = None;
                    }
                    Ok(Reply::Run(result)) => {
                        panel.status = if result.timed_out {
                            "Test timed out".into()
                        } else if result.verified_at_finish {
                            "Verified at completion · applies only to the tested IDs".into()
                        } else if result.exit_code == Some(0) {
                            "Exit 0 · workspace or branch changed, result not verified".into()
                        } else {
                            format!("Test failed · exit {:?}", result.exit_code)
                        };
                        if result.retained_path.is_some() {
                            panel.status.push_str(" · Worktree retained for inspection");
                        }
                        panel.result = Some(result);
                    }
                    Ok(Reply::OrderedPreview(plan))=>{panel.preview=None;panel.result=None;panel.ordered_result=None;panel.status="Ordered integration ready · test the combined tree".into();panel.ordered_preview=Some(plan);},
                    Ok(Reply::OrderedRun(test))=>{panel.status=if test.run.verified_at_finish {"Ordered tree verified · review first merge".into()}else{"Ordered test did not verify · inspect result".into()};panel.ordered_result=Some(test);},
                    Ok(Reply::OrderedReview(candidate,test))=>{panel.candidate=Some(candidate);panel.ordered_result=Some(test);panel.status="Review the first staged merge. Later branches require a fresh test after commit.".into();},
                    Err(error) => panel.status = error,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn command_matches(&self, cx: &App) -> bool {
        let field = self.input.read(cx);
        !field.is_composing() && self.tested_command.as_deref() == Some(field.value().trim())
    }
    fn advance_merge(&mut self, confirm: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if !self.command_matches(cx) {
            self.status = "Command changed. Test again.".into();
            self.candidate = None;
            cx.notify();
            return;
        }
        if confirm {
            if let Some(candidate) = self.candidate.take() {
                self.result = None;
                self.request(Action::Stage(candidate), cx);
            }
        } else if let (Some(plan), Some(result)) = (self.preview.clone(), self.result.clone()) {
            self.request(Action::Review(plan, result), cx);
        }
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.preview.clone() else {
            return;
        };
        let command = self.input.read(cx);
        if command.is_composing() {
            return;
        }
        let command = command.value().trim().to_owned();
        self.request(Action::Run(preview, command), cx);
    }
    pub fn prepare_order(&mut self, left: &str, right: &str, cx: &mut Context<Self>) {
        let field = self.order.read(cx);
        if self.busy
            || field.is_composing()
            || !field.value().trim().is_empty()
            || self.candidate.is_some()
            || self.ordered_result.is_some()
        {
            self.status = "Finish your current review or clear the order field first.".into();
        } else {
            self.order
                .update(cx, |input, cx| input.set(format!("{left}, {right}"), cx));
            self.ordered_preview = None;
            self.status =
                "Order prepared. Adjust it and preview the current commits before testing.".into();
        }
        cx.notify();
    }
    fn preview_order(&mut self, cx: &mut Context<Self>) {
        if self.order.read(cx).is_composing() {
            return;
        }
        let branches = self
            .order
            .read(cx)
            .value()
            .split(',')
            .map(str::trim)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        self.request(Action::OrderedPreview(branches), cx);
    }
    fn run_order(&mut self, cx: &mut Context<Self>) {
        if self.input.read(cx).is_composing() {
            return;
        }
        if let Some(plan) = self.ordered_preview.clone() {
            if !self.order_matches(&plan, cx) {
                self.status = "Branch order changed. Preview again.".into();
                cx.notify();
                return;
            }
            self.request(
                Action::OrderedRun(plan, self.input.read(cx).value().trim().to_owned()),
                cx,
            )
        }
    }
    fn order_matches(&self, plan: &core::OrderedPreview, cx: &App) -> bool {
        let current = self
            .order
            .read(cx)
            .value()
            .split(',')
            .map(str::trim)
            .collect::<Vec<_>>();
        !self.order.read(cx).is_composing()
            && current.len() == plan.steps.len()
            && current
                .iter()
                .zip(&plan.steps)
                .all(|(name, step)| *name == step.branch)
    }
    fn advance_order(&mut self, confirm: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if !self.command_matches(cx)
            || self
                .ordered_result
                .as_ref()
                .is_none_or(|test| !self.order_matches(&test.plan, cx))
        {
            self.status = "Command changed. Test again.".into();
            self.candidate = None;
            cx.notify();
            return;
        }
        if confirm {
            if let Some(candidate) = self.candidate.take() {
                self.request(Action::Stage(candidate), cx)
            }
        } else if let Some(test) = self.ordered_result.clone() {
            self.request(Action::OrderedReview(test), cx)
        }
    }
}

enum Reply {
    Branches(Vec<String>),
    Preview(Preview),
    Run(TestResult),
    Review(core::MergeCandidate, TestResult),
    Staged(String),
    OrderedPreview(core::OrderedPreview),
    OrderedRun(core::OrderedTest),
    OrderedReview(core::MergeCandidate, core::OrderedTest),
}

impl Render for Integration {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stale = (self.result.is_some() || self.ordered_result.is_some())
            && !self.command_matches(cx)
            || self
                .ordered_result
                .as_ref()
                .is_some_and(|test| !self.order_matches(&test.plan, cx));
        let mut page = div()
            .id("integration")
            .overflow_y_scroll()
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .text_sm()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_lg()
                            .text_color(rgb(MINT))
                            .child(super::locale::tr("Integration check")),
                    )
                    .child(
                        button("Local branches")
                            .on_click(cx.listener(|s, _, _, cx| s.request(Action::Branches, cx))),
                    ),
            )
            .child(
                div()
                    .text_color(rgb(if stale { 0xffbc87 } else { MUTED }))
                    .child(if stale {
                        super::locale::tr(
                            "Command or branch order changed. Review the inputs and test again.",
                        )
                        .into()
                    } else {
                        self.status.clone()
                    }),
            );
        let mut branches = div()
            .id("integration-branches")
            .max_h(px(130.))
            .overflow_y_scroll();
        for (index, name) in self.branches.iter().enumerate() {
            let chosen = name.clone();
            branches = branches.child(
                div()
                    .id(("branch", index))
                    .flex()
                    .gap_3()
                    .items_center()
                    .p_2()
                    .child(div().flex_1().child(name.clone()))
                    .child(button("Preview").on_click(cx.listener(move |s, _, _, cx| {
                        if s.busy {
                            return;
                        }
                        s.preview = None;
                        s.result = None;
                        s.request(Action::Preview(chosen.clone()), cx);
                    }))),
            );
        }
        page = page.child(branches);
        page = page
            .child(super::locale::tr("Ordered branches, comma-separated"))
            .child(div().h(px(30.)).bg(rgb(0x17232b)).child(self.order.clone()))
            .child(
                button("Preview ordered integration")
                    .on_click(cx.listener(|s, _, _, cx| s.preview_order(cx))),
            );
        if let Some(plan) = &self.ordered_preview {
            let order = plan
                .steps
                .iter()
                .enumerate()
                .map(|(i, s)| format!("{}. {} · {}", i + 1, s.branch, s.oid))
                .collect::<Vec<_>>()
                .join("\n");
            page=page.child(div().border_1().border_color(rgb(EDGE)).p_3().child(format!("Base {} · {}",plan.base_branch,plan.base_oid)).child(order))
                .child(div().text_color(rgb(MUTED)).child(super::locale::tr("Test the combined temporary tree. Only the first branch can be staged; commit it and re-test the remainder.")))
                .child(div().h(px(30.)).bg(rgb(0x17232b)).child(self.input.clone()))
                .child(button("Test ordered tree").on_click(cx.listener(|s,_,_,cx|s.run_order(cx))));
        }
        if let Some(test) = &self.ordered_result {
            page = page.child(
                div()
                    .border_1()
                    .border_color(rgb(EDGE))
                    .p_3()
                    .child(format!(
                        "Combined tree {} · exit {:?} · verified at completion {}",
                        test.plan
                            .steps
                            .last()
                            .map(|s| s.tree.as_str())
                            .unwrap_or("?"),
                        test.run.exit_code,
                        test.run.verified_at_finish
                    ))
                    .child(test.run.run_id.clone())
                    .when_some(test.run.retained_path.as_ref(), |page, path| {
                        page.child(format!(
                            "Files retained at {} for inspection",
                            path.display()
                        ))
                    })
                    .child(test.run.output.clone()),
            );
            if test.run.verified_at_finish && !self.busy && !stale {
                if let Some(candidate) = &self.candidate {
                    let review = candidate.review();
                    page = page.child(
                        div()
                            .border_1()
                            .border_color(rgb(EDGE))
                            .p_3()
                            .child(format!(
                                "Stage {} into {} · no commit or push",
                                review.target, review.branch
                            ))
                            .child(format!(
                                "Base {} · target {}",
                                review.head, review.target_head
                            ))
                            .child(review.summary.clone()),
                    );
                }
                page = page.child(if self.candidate.is_some() {
                    button("Confirm stage first merge")
                        .on_click(cx.listener(|s, _, _, cx| s.advance_order(true, cx)))
                } else {
                    button("Review first merge")
                        .on_click(cx.listener(|s, _, _, cx| s.advance_order(false, cx)))
                });
            }
        }
        if let Some(preview) = &self.preview {
            page = page.child(
                div()
                    .id("integration-provenance")
                    .border_1()
                    .border_color(rgb(EDGE))
                    .p_3()
                    .child(format!(
                        "Base {} · {}",
                        preview.base_branch, preview.base_oid
                    ))
                    .child(format!(
                        "Target {} · {}",
                        preview.target_branch, preview.target_oid
                    ))
                    .child(format!(
                        "Merged tree · {}",
                        preview.merged_tree.as_deref().unwrap_or("conflict")
                    ))
                    .child(div().mt_2().child(preview.details.clone())),
            );
            if preview.merged_tree.is_some() {
                page = page.child(div().text_color(rgb(MUTED))
                    .child(super::locale::tr("Run a command you trust in a temporary Worktree with your user permissions. Generated files may retain it for inspection.")))
                    .child(div().h(px(30.)).bg(rgb(0x17232b)).child(self.input.clone()))
                    .when(!self.busy, |page| page.child(button("Run test in temporary Worktree")
                        .on_click(cx.listener(|s, _, _, cx| s.run(cx)))));
            }
        }
        if let Some(result) = &self.result {
            if result.verified_at_finish && !self.busy && !stale {
                if let Some(candidate) = &self.candidate {
                    let review = candidate.review();
                    page = page
                        .child(format!(
                            "Merge {} into {} · no commit or push",
                            review.target, review.branch
                        ))
                        .child(review.summary.clone())
                        .child(
                            button("Confirm stage merge")
                                .on_click(cx.listener(|s, _, _, cx| s.advance_merge(true, cx))),
                        );
                } else {
                    page = page.child(
                        button("Review tested merge")
                            .on_click(cx.listener(|s, _, _, cx| s.advance_merge(false, cx))),
                    );
                }
            }
            page = page.child(
                div()
                    .id("integration-result")
                    .p_3()
                    .border_1()
                    .border_color(rgb(EDGE))
                    .child(format!(
                        "Tested base {} · target {}",
                        result.base_oid, result.target_oid
                    ))
                    .child(format!(
                        "Tree {} · temporary commit {}",
                        result.merged_tree, result.test_commit
                    ))
                    .child(format!(
                        "Exit {:?}{}",
                        result.exit_code,
                        if result.timed_out {
                            " · timed out"
                        } else {
                            ""
                        }
                    ))
                    .when_some(result.retained_path.as_ref(), |page, path| {
                        page.child(format!(
                            "Files retained at {} for inspection",
                            path.display()
                        ))
                    })
                    .child(result.run_id.clone())
                    .child(div().mt_2().child(result.output.clone())),
            );
        }
        page
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Integration {
    pub(super) fn test_prepared_order(&mut self, cx: &mut Context<Self>) {
        assert_eq!(self.order.read(cx).value(), "left, right");
        self.prepare_order("right", "left", cx);
        assert_eq!(self.order.read(cx).value(), "left, right");
        assert!(!self.busy && self.candidate.is_none() && self.ordered_preview.is_none());
        let plan = core::OrderedPreview {
            base_branch: "main".into(),
            base_oid: String::new(),
            steps: ["left", "right"]
                .into_iter()
                .map(|name| core::OrderedStep {
                    branch: name.into(),
                    oid: String::new(),
                    tree: String::new(),
                    commit: String::new(),
                })
                .collect(),
        };
        assert!(self.order_matches(&plan, cx));
        self.order
            .update(cx, |i, cx| i.set("right, left".into(), cx));
        assert!(!self.order_matches(&plan, cx));
        self.tested_command = Some("exit 0".into());
        self.input.update(cx, |i, cx| i.set("exit 0".into(), cx));
        assert!(self.command_matches(cx));
        self.input.update(cx, |i, cx| i.set("exit 1".into(), cx));
        self.advance_merge(true, cx);
        assert!(!self.command_matches(cx) && !self.busy && self.status.contains("Command changed"));
    }
}
