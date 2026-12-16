use super::*;
use kitweft_core::git_actions::{self as git, Branches, Hunk, HunkCommitReview, IndexReview};
use kitweft_core::integrate::{SnapshotRun, test_index, validate_index_run};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct PrepareFeedback(pub String);
impl EventEmitter<PrepareFeedback> for Source {}

struct Feedback {
    hunk: Arc<Hunk>,
    rows: Vec<(git::ReviewLine, Entity<TextInput>)>,
}
impl Feedback {
    fn notes(&self, cx: &App) -> Option<std::collections::BTreeMap<usize, String>> {
        let mut notes = std::collections::BTreeMap::new();
        for (i, (_, field)) in self.rows.iter().enumerate() {
            let field = field.read(cx);
            if field.is_composing() {
                return None;
            }
            if !field.value().trim().is_empty() {
                notes.insert(i, field.value().to_owned());
            }
        }
        Some(notes)
    }
}

pub struct Source {
    feedback: Option<Feedback>,
    root: PathBuf,
    field: Entity<TextInput>,
    test_command: Entity<TextInput>,
    test: Option<(String, SnapshotRun)>,
    test_required: bool,
    unsaved: bool,
    edited_during_test: Arc<AtomicBool>,
    view: View,
    pub busy: bool,
    notice: String,
}

enum View {
    Branches(Branches),
    Hunks(Vec<Arc<Hunk>>),
    Review(IndexReview, String),
    HunkReview(Arc<HunkCommitReview>),
    Idle,
}

impl Source {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let test_command = cx.new(|cx| TextInput::new(cx, "Test command"));
        cx.observe(&test_command, |_, _, cx| cx.notify()).detach();
        Self {
            root,
            feedback: None,
            field: cx.new(|cx| TextInput::new(cx, "Branch or commit message")),
            test_command,
            test: None,
            test_required: false,
            unsaved: false,
            edited_during_test: Arc::default(),
            view: View::Idle,
            busy: false,
            notice: "Select a local action".into(),
        }
    }
    fn review_lines(&mut self, hunk: Arc<Hunk>, cx: &mut Context<Self>) {
        if self.busy || self.feedback.is_some() {
            return;
        }
        match hunk.review_lines() {
            Ok(lines) => {
                let rows = lines
                    .into_iter()
                    .map(|line| (line, cx.new(|cx| TextInput::new(cx, "Line comment"))))
                    .collect();
                self.feedback = Some(Feedback { hunk, rows });
                self.notice = locale::tr("Only commented lines go into the AI draft").into();
            }
            Err(error) => self.notice = error,
        }
        cx.notify();
    }

    fn prepare_summary(
        &mut self,
        cx: &mut Context<Self>,
        build: impl FnOnce(&Path) -> Result<String, String> + Send + 'static,
    ) {
        if self.busy || self.feedback.is_some() {
            return;
        }
        self.busy = true;
        self.notice = "Working…".into();
        let root = self.root.clone();
        let job = cx.background_executor().spawn(async move { build(&root) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(prompt) => {
                        s.notice.clear();
                        cx.emit(PrepareFeedback(prompt))
                    }
                    Err(error) => s.notice = error,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn prepare_feedback(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(editor) = &self.feedback else { return };
        let Some(notes) = editor.notes(cx) else {
            self.notice = locale::tr("Finish typing first").into();
            cx.notify();
            return;
        };
        let hunk = editor.hunk.clone();
        let root = self.root.clone();
        self.busy = true;
        let job = cx
            .background_executor()
            .spawn(async move { (hunk.feedback(&root, &notes), notes) });
        cx.spawn(async move |this, cx| {
            let (result, notes) = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                if s.feedback.as_ref().and_then(|f| f.notes(cx)) != Some(notes) {
                    s.notice = locale::tr("Comments changed. Prepare the draft again.").into();
                } else {
                    match result {
                        Ok(prompt) => {
                            s.notice.clear();
                            cx.emit(PrepareFeedback(prompt))
                        }
                        Err(error) => s.notice = error,
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn request(
        &mut self,
        cx: &mut Context<Self>,
        op: impl FnOnce(&Path) -> Result<(View, String), String> + Send + 'static,
    ) {
        if self.busy {
            return;
        }
        if self.feedback.is_some() {
            self.notice = locale::tr("Discard comments before changing Git views").into();
            cx.notify();
            return;
        }
        self.busy = true;
        self.notice = "Working…".into();
        let root = self.root.clone();
        let job = cx.background_executor().spawn(async move { op(&root) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok((view, notice)) => {
                        s.test = None;
                        s.test_required = false;
                        s.view = view;
                        s.notice = notice;
                        s.field.update(cx, |i, cx| i.set(String::new(), cx));
                    }
                    Err(e) => {
                        s.notice = e;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn hunks(&mut self, file: PathBuf, staged: bool, cx: &mut Context<Self>) {
        self.request(cx, move |root| {
            let hunks = git::hunks(root, &file, staged)?;
            if hunks.is_empty() {
                return Err(
                    "No selectable text hunks. New and binary files use whole-file staging.".into(),
                );
            }
            Ok((
                View::Hunks(hunks.into_iter().map(Arc::new).collect()),
                file.display().to_string(),
            ))
        });
    }

    pub fn branches(&mut self, cx: &mut Context<Self>) {
        self.request(cx, |root| {
            let info = git::branches(root)?;
            let branch = info
                .current
                .as_deref()
                .unwrap_or("Detached HEAD")
                .to_string();
            Ok((View::Branches(info), format!("Current · {branch}")))
        });
    }

    pub fn review(&mut self, cx: &mut Context<Self>) {
        self.request(cx, |root| {
            let review = git::review_index(root)?;
            let diff = kitweft_core::git::staged_diff(root)?;
            if git::review_index(root)? != review {
                return Err("Index changed during review. Inspect again.".into());
            }
            let message = format!(
                "Review all {} staged paths before committing",
                review.staged.len()
            );
            Ok((View::Review(review, diff), message))
        });
    }

    pub(super) fn watching_edits(&self) -> bool {
        self.test_required && !self.unsaved
    }

    pub fn sync_unsaved(&mut self, dirty: bool, cx: &mut Context<Self>) {
        self.unsaved = dirty;
        if dirty && self.test_required {
            self.edited_during_test.store(true, Ordering::Release);
            self.test = None;
            self.notice = "Unsaved editor changes. Review the index again.".into();
        }
        cx.notify();
    }
    fn run_index_test(&mut self, cx: &mut Context<Self>) {
        let View::Review(index, _) = &self.view else {
            return;
        };
        if self.busy || self.test_command.read(cx).is_composing() {
            return;
        }
        self.test_required = true;
        if self.unsaved {
            self.notice = "Save all editor tabs before testing a commit candidate.".into();
            cx.notify();
            return;
        }
        let index = index.clone();
        let root = self.root.clone();
        let command = self.test_command.read(cx).value().trim().to_owned();
        self.test = None;
        self.busy = true;
        self.edited_during_test = Arc::default();
        let edited = self.edited_during_test.clone();
        self.notice = "Testing staged files in a temporary worktree…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let result = test_index(&root, &index, &command).map(|mut run| {
                run.verified_at_finish &= !edited.load(Ordering::Acquire);
                run.run_id = super::integrate::record_test(
                    &root,
                    run.tree_id(),
                    run.exit_code,
                    run.timed_out,
                    run.verified_at_finish,
                    &run.run_id,
                );
                run
            });
            (command, result)
        });
        cx.spawn(async move |this, cx| {
            let (command, result) = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(run) if s.edited_during_test.load(Ordering::Acquire) || s.unsaved => {
                        s.notice = format!(
                            "{} · Editor changed during testing. Save and retest.",
                            run.run_id
                        );
                    }
                    Ok(run) => {
                        s.notice = if run.verified_at_finish {
                            "Staged tree passed at test completion. Commit will recheck it."
                        } else {
                            "Test did not verify this tree. Review the output or refresh the index."
                        }
                        .into();
                        s.test = Some((command, run));
                    }
                    Err(e) => s.notice = e,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn command_changed(&self, cx: &App) -> bool {
        self.test.as_ref().is_some_and(|(cmd, _)| {
            let input = self.test_command.read(cx);
            input.is_composing() || input.value().trim() != cmd
        })
    }
    fn confirm(&mut self, cx: &mut Context<Self>) {
        let field = self.field.read(cx);
        if self.busy || field.is_composing() {
            return;
        }
        let text = field.value().trim().to_string();
        match &self.view {
            View::Branches(_) => self.request(cx, move |root| {
                git::create_branch(root, &text)?;
                Ok((
                    View::Branches(git::branches(root)?),
                    format!("Switched to {text}"),
                ))
            }),
            View::Review(review, _) => {
                let review = review.clone();
                if self.command_changed(cx) {
                    self.notice =
                        "Test command changed. Run it again or review a fresh index.".into();
                    cx.notify();
                    return;
                }
                if self.test_required && self.test.is_none() {
                    self.notice =
                        "No valid run. Test again or explicitly refresh the index review.".into();
                    cx.notify();
                    return;
                }
                let evidence = self.test.clone();
                self.request(cx, move |root| {
                    if let Some((_, run)) = &evidence {
                        validate_index_run(root, &review, run)?;
                    }
                    let oid = git::commit_reviewed(root, &review, &text)?;
                    let mut message = format!("Committed {oid}");
                    if let Some((_, run)) = evidence {
                        message.push_str(&format!(" · Tested by {}", run.run_id));
                    }
                    Ok((View::Idle, message))
                });
            }
            View::HunkReview(review) => {
                let review = Arc::clone(review);
                self.request(cx, move |root| {
                    let oid = git::commit_staged_hunk(root, &review, &text)?;
                    Ok((View::Idle, format!("Committed selected hunk {oid}")))
                });
            }
            _ => {}
        }
    }
}

impl Render for Source {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let changed = self.command_changed(cx);
        let mut page = div()
            .id("source")
            .size_full()
            .flex()
            .flex_col()
            .text_sm()
            .p_4()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        button("Local branches")
                            .on_click(cx.listener(|s, _, _, cx| s.branches(cx))),
                    )
                    .child(
                        button("Review index").on_click(cx.listener(|s, _, _, cx| s.review(cx))),
                    ),
            )
            .child(div().text_color(rgb(if changed {0xffbc87}else{MINT})).child(if changed {
                super::locale::tr("The displayed result belongs to a different command. Run the current test before committing.").into()
            }else{self.notice.clone()}));
        let mut content = div().id("details").overflow_y_scroll().flex_1().min_h_0();
        if let Some(editor) = &self.feedback {
            content = content
                .child(editor.hunk.path.display().to_string())
                .child(
                    button("Prepare AI draft")
                        .on_click(cx.listener(|s, _, _, cx| s.prepare_feedback(cx))),
                )
                .child(button("Copy comments").on_click(cx.listener(|s, _, _, cx| {
                    let Some(editor) = &s.feedback else { return };
                    match editor.notes(cx) {
                        None => s.notice = locale::tr("Finish typing first").into(),
                        Some(notes) if notes.is_empty() => {
                            s.notice = locale::tr("No comments to copy").into()
                        }
                        Some(notes) => {
                            let text = notes
                                .into_iter()
                                .map(|(i, note)| {
                                    let line = &editor.rows[i].0;
                                    format!("{}{}  {note}", line.sign, line.number)
                                })
                                .collect::<Vec<_>>()
                                .join("\n");
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            s.notice = locale::tr("Comments copied without code").into();
                        }
                    }
                    cx.notify();
                })))
                .child(
                    button("Discard comments").on_click(cx.listener(|s, _, _, cx| {
                        if !s.busy {
                            s.feedback = None;
                            cx.notify()
                        }
                    })),
                );
            for (line, field) in &editor.rows {
                content = content
                    .child(
                        div()
                            .py_1()
                            .text_color(rgb(if line.sign == '+' { MINT } else { 0xffbc87 }))
                            .child(format!("{}{}  {}", line.sign, line.number, line.text)),
                    )
                    .child(div().h(px(32.)).bg(rgb(0x17232b)).child(field.clone()));
            }
            return page.child(content);
        }
        match &self.view {
            View::Branches(info) => {
                for (idx, name) in info.local.iter().enumerate() {
                    let name = name.clone();
                    let current = info.current.as_ref() == Some(&name);
                    content = content.child(
                        div()
                            .id(("branch", idx))
                            .flex()
                            .items_center()
                            .justify_between()
                            .p_2()
                            .child(name.clone())
                            .when_some(info.current.clone().filter(|_| !current), |d, head| {
                                let base = name.clone();
                                d.child(button("Draft PR into this branch").on_click(cx.listener(
                                    move |s, _, _, cx| {
                                        let (base, head) = (base.clone(), head.clone());
                                        s.prepare_summary(cx, move |root| {
                                            git::pull_request_prompt(root, &base, &head)
                                        });
                                    },
                                )))
                            })
                            .when(!current, |d| {
                                d.child(button("Switch").on_click(cx.listener(
                                    move |s, _, _, cx| {
                                        let name = name.clone();
                                        s.request(cx, move |root| {
                                            git::switch_branch(root, &name)?;
                                            Ok((
                                                View::Branches(git::branches(root)?),
                                                format!("Switched to {name}"),
                                            ))
                                        });
                                    },
                                )))
                            })
                            .when(current, |d| d.child(super::locale::tr("Current"))),
                    );
                }
            }
            View::Hunks(hunks) => {
                for (i, hunk) in hunks.iter().enumerate() {
                    let hunk = hunk.clone();
                    let feedback = hunk.clone();
                    let selected = Arc::clone(&hunk);
                    let staged = hunk.staged;
                    content = content.child(
                        div()
                            .id(("hunk", i))
                            .border_b_1()
                            .border_color(rgb(EDGE))
                            .py_3()
                            .child(button("Review lines").on_click(
                                cx.listener(move |s, _, _, cx| {
                                    s.review_lines(feedback.clone(), cx)
                                }),
                            ))
                            .child(div().child(String::from_utf8_lossy(&hunk.patch).into_owned()))
                            .child(
                                button(if hunk.staged {
                                    "Unstage hunk"
                                } else {
                                    "Stage hunk"
                                })
                                .on_click(cx.listener(
                                    move |s, _, _, cx| {
                                        let hunk = hunk.clone();
                                        s.request(cx, move |root| {
                                            git::apply_hunk(root, &hunk)?;
                                            let next = git::hunks(root, &hunk.path, hunk.staged)?;
                                            Ok((
                                                View::Hunks(
                                                    next.into_iter().map(Arc::new).collect(),
                                                ),
                                                "Index updated · working file unchanged".into(),
                                            ))
                                        });
                                    },
                                )),
                            )
                            .when(staged, |row| {
                                row.child(button("Review hunk commit").on_click(cx.listener(
                                    move |s, _, _, cx| {
                                        let selected = Arc::clone(&selected);
                                        s.request(cx, move |root| {
                                            let review = git::review_staged_hunk(root, &selected)?;
                                            Ok((
                                                View::HunkReview(Arc::new(review)),
                                                "Review this single-hunk commit before confirming"
                                                    .into(),
                                            ))
                                        });
                                    },
                                )))
                            }),
                    );
                }
            }
            View::Review(review, diff) => {
                let expected = review.clone();
                content=content.child(format!("Index tree {}",review.tree))
                    .child(button("Draft commit message").on_click(cx.listener(move|s,_,_,cx|{
                        let expected=expected.clone();
                        s.prepare_summary(cx,move|root|git::commit_prompt(root,&expected));
                    })))
                    .child(super::locale::tr("Optional trusted command · temporary checkout, normal user permissions. Unstaged or untracked inputs prevent verification."))
                    .child(div().h(px(32.)).bg(rgb(0x17232b)).child(self.test_command.clone()))
                    .child(button("Run staged test").on_click(cx.listener(|s,_,_,cx|s.run_index_test(cx))));
                if let Some((command, run)) = &self.test {
                    content = content
                        .child(format!(
                            "{} · {command} · {:?} · {}",
                            run.run_id, run.exit_code, run.commit
                        ))
                        .when_some(run.retained_path.as_ref(), |d, path| {
                            d.child(format!("Retained · {}", path.display()))
                        })
                        .child(run.output.clone());
                }
                for file in &review.staged {
                    content = content.child(
                        div()
                            .text_color(rgb(MINT))
                            .child(file.display().to_string()),
                    );
                }
                content = content.child(div().mt_3().child(diff.clone()));
            }
            View::HunkReview(review) => {
                content = content.child(
                    div()
                        .text_color(rgb(MINT))
                        .child(review.path.display().to_string()),
                );
                content = content.child(div().mt_3().child(review.preview.clone()));
            }
            View::Idle => {}
        }
        page = page.child(content);
        if !self.busy
            && matches!(
                self.view,
                View::Branches(_) | View::Review(..) | View::HunkReview(_)
            )
        {
            let branch = matches!(self.view, View::Branches(_));
            page = page
                .child(div().text_color(rgb(MUTED)).child(if branch {
                    super::locale::tr("New local branch name")
                } else {
                    if matches!(self.view, View::HunkReview(_)) {
                        super::locale::tr("Commit message · includes only the reviewed hunk")
                    } else {
                        super::locale::tr("Commit message · includes every staged path shown above")
                    }
                }))
                .child(
                    div()
                        .bg(rgb(0x17232b))
                        .h(px(if branch { 30. } else { 90. }))
                        .child(self.field.clone()),
                )
                .when(!changed, |page| {
                    page.child(
                        button(if branch {
                            "Create & switch"
                        } else if matches!(self.view, View::HunkReview(_)) {
                            "Commit selected hunk"
                        } else {
                            "Commit reviewed index"
                        })
                        .on_click(cx.listener(|s, _, _, cx| s.confirm(cx))),
                    )
                });
        }
        page
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Source {
    pub(super) fn fixture_feedback(&mut self, cx: &mut Context<Self>) {
        let h = git::hunks(&self.root, Path::new("example.txt"), false)
            .unwrap()
            .remove(0);
        self.review_lines(Arc::new(h), cx);
        let feedback = self.feedback.as_ref().unwrap();
        for (i, text) in ["old", "new"].into_iter().enumerate() {
            feedback.rows[i]
                .1
                .update(cx, |f, cx| f.set(text.into(), cx));
        }
        self.prepare_feedback(cx);
    }
    pub(super) fn test_command_change(&mut self, cx: &mut Context<Self>) {
        assert!(
            self.test
                .as_ref()
                .is_some_and(|(_, run)| run.verified_at_finish),
            "{}",
            self.notice
        );
        assert!(!self.command_changed(cx));
        self.test_command
            .update(cx, |i, cx| i.set("exit 1".into(), cx));
        assert!(self.command_changed(cx));
        self.field
            .update(cx, |i, cx| i.set("Stale command".into(), cx));
        self.confirm(cx);
        assert!(!self.busy && self.notice.contains("command changed"));
    }
    pub(super) fn test_delayed_check(&mut self, cx: &mut Context<Self>) {
        assert!(matches!(self.view, View::Review(..)), "{}", self.notice);
        self.test_command
            .update(cx, |i, cx| i.set("sleep 0.3".into(), cx));
        self.run_index_test(cx);
        assert!(self.busy);
    }
    pub(super) fn test_commit_refused(&mut self, cx: &mut Context<Self>) {
        assert!(
            self.test.is_none() && self.notice.contains("Editor changed"),
            "{}",
            self.notice
        );
        self.field
            .update(cx, |i, cx| i.set("Must never commit".into(), cx));
        self.confirm(cx);
        assert!(
            !self.busy && self.notice.contains("No valid run"),
            "{}",
            self.notice
        );
    }
}
