use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::git_ops::{self as git, IgnoreReview, Operation, Progress, Review};
use std::path::{Path, PathBuf};

pub struct GitOps {
    root: PathBuf,
    target: Entity<TextInput>,
    ignore_input: Entity<TextInput>,
    ignore_review: Option<IgnoreReview>,
    ignore_base: Option<Option<Vec<u8>>>,
    review: Option<Review>,
    progress: Option<Progress>,
    busy: bool,
    confirm_abort: bool,
    notice: String,
}
impl GitOps {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            root,
            target: cx.new(|cx| TextInput::new(cx, "Target branch")),
            ignore_input: cx.new(|cx| TextInput::new(cx, "Ignore pattern")),
            ignore_review: None,
            ignore_base: None,
            review: None,
            progress: None,
            busy: false,
            confirm_abort: false,
            notice: "Review a local Git operation".into(),
        }
    }
    pub fn busy(&self) -> bool {
        self.busy
    }
    fn request(
        &mut self,
        cx: &mut Context<Self>,
        task: impl FnOnce(&Path) -> Result<(Option<Review>, String), String> + Send + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.notice = "Checking Git…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx.background_executor().spawn(async move {
            let result = task(&root);
            let status = git::progress(&root);
            (result, status)
        });
        cx.spawn(async move |this, cx| {
            let (result, status) = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.progress = status.ok();
                match result {
                    Ok((review, note)) => {
                        s.review = review;
                        s.notice = note;
                    }
                    Err(error) => {
                        s.review = None;
                        s.notice = error;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn inspect(&mut self, operation: Operation, cx: &mut Context<Self>) {
        self.confirm_abort = false;
        self.request(cx, move |root| {
            let review = git::review(root, operation)?;
            Ok((
                Some(review),
                "Confirm target and affected paths before running".into(),
            ))
        });
    }
    fn inspect_input(&mut self, mode: u8, cx: &mut Context<Self>) {
        let field = self.target.read(cx);
        if field.is_composing() {
            return;
        }
        let name = field.value().trim().to_owned();
        let operation = match mode {
            0 => Operation::Merge(name),
            1 => Operation::Rebase(name),
            2 => Operation::CherryPick(name),
            _ => Operation::DeleteBranch(name),
        };
        self.inspect(operation, cx);
    }
    fn start(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.review.clone() else {
            return;
        };
        self.request(cx, move |root| {
            let outcome = git::begin(root, &review);
            let note = match outcome {
                Ok(result) => format!("Git operation finished or awaits Continue · {result}"),
                Err(error) => {
                    format!("Git stopped · {error}. Check conflicts and choose Continue or Abort.")
                }
            };
            Ok((None, note))
        });
    }
    fn continue_work(&mut self, cx: &mut Context<Self>) {
        self.confirm_abort = false;
        self.request(cx, |root| {
            git::continue_operation(root).map(|message| (None, format!("Continued · {message}")))
        });
    }
    fn abort_work(&mut self, cx: &mut Context<Self>) {
        if !self.confirm_abort {
            self.confirm_abort = true;
            self.notice="Confirm Abort to restore the pre-operation state. Conflict resolution work may be discarded.".into();
            cx.notify();
            return;
        }
        self.confirm_abort = false;
        self.request(cx, |root| {
            git::abort(root).map(|message| (None, format!("Aborted · {message}")))
        });
    }
    fn status(&mut self, cx: &mut Context<Self>) {
        self.review = None;
        self.confirm_abort = false;
        self.request(cx, |root| {
            Ok((None, format!("Git state · {:?}", git::progress(root)?)))
        });
    }
    fn load_ignore(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.ignore_review = None;
        self.ignore_base = None;
        self.notice = "Loading .gitignore…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx.background_executor().spawn(async move {
            git::review_ignore(&root, "").and_then(|r| {
                let content = String::from_utf8(r.original.clone().unwrap_or_default())
                    .map_err(|e| e.to_string())?;
                Ok((content, r.original))
            })
        });
        let input = self.ignore_input.clone();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok((value, base)) => {
                        input.update(cx, |i, cx| i.set(value, cx));
                        s.ignore_base = Some(base);
                        s.notice = ".gitignore loaded".into();
                    }
                    Err(error) => s.notice = error,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn preview_ignore(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.ignore_input.read(cx).is_composing() {
            return;
        }
        if self.ignore_base.is_none() {
            self.notice = "Load .gitignore before editing".into();
            cx.notify();
            return;
        }
        let content = self.ignore_input.read(cx).value().to_owned();
        self.busy = true;
        self.notice = "Reviewing .gitignore…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { git::review_ignore(&root, &content) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(review) if s.ignore_base.as_ref() == Some(&review.original) => {
                        s.notice = format!(".gitignore reviewed · {} bytes", review.proposed.len());
                        s.ignore_review = Some(review);
                    }
                    Ok(_) => {
                        s.notice = ".gitignore changed since load. Load again".into();
                        s.ignore_review = None;
                    }
                    Err(error) => {
                        s.notice = error;
                        s.ignore_review = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn save_ignore(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.ignore_input.read(cx).is_composing() {
            return;
        }
        let Some(review) = self.ignore_review.take() else {
            return;
        };
        if self.ignore_input.read(cx).value().as_bytes() != review.proposed {
            self.notice = "Editor changed. Review .gitignore again".into();
            cx.notify();
            return;
        }
        self.ignore_base = None;
        self.request(cx, move |root| {
            git::apply_ignore(root, &review).map(|_| (None, ".gitignore saved".into()))
        });
    }
}
impl Render for GitOps {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div()
            .id("git-operations")
            .size_full()
            .flex()
            .flex_col()
            .p_5()
            .gap_3()
            .bg(rgb(0x11161c))
            .text_sm()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(rgb(MINT))
                            .font_weight(FontWeight::BOLD)
                            .child(super::locale::tr("Local Git operations")),
                    )
                    .child(
                        button("Refresh state").on_click(cx.listener(|s, _, _, cx| s.status(cx))),
                    ),
            )
            .child(div().text_color(rgb(MUTED)).child(self.notice.clone()));
        if let Some(state) = self.progress {
            page = page.child(
                div()
                    .text_color(rgb(if state == Progress::Conflict {
                        0xffa39a
                    } else {
                        MINT
                    }))
                    .child(format!("State · {state:?}")),
            );
            if state != Progress::Ready && !self.busy {
                page = page.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            button("Continue after resolving")
                                .on_click(cx.listener(|s, _, _, cx| s.continue_work(cx))),
                        )
                        .child(
                            button(if self.confirm_abort {
                                "Confirm Abort"
                            } else {
                                "Abort"
                            })
                            .on_click(cx.listener(|s, _, _, cx| s.abort_work(cx))),
                        ),
                );
            }
        }
        if !self.busy && self.progress.is_none_or(|p| p == Progress::Ready) {
            page = page
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(super::locale::tr("Existing local branch or full commit ID")),
                )
                .child(
                    div()
                        .h(px(32.))
                        .bg(rgb(0x17232b))
                        .child(self.target.clone()),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            button("Review merge")
                                .on_click(cx.listener(|s, _, _, cx| s.inspect_input(0, cx))),
                        )
                        .child(
                            button("Review rebase")
                                .on_click(cx.listener(|s, _, _, cx| s.inspect_input(1, cx))),
                        )
                        .child(
                            button("Review cherry-pick")
                                .on_click(cx.listener(|s, _, _, cx| s.inspect_input(2, cx))),
                        )
                        .child(
                            button("Review branch delete")
                                .on_click(cx.listener(|s, _, _, cx| s.inspect_input(3, cx))),
                        ),
                );
            page = page.child(
                div()
                    .flex()
                    .gap_2()
                    .child(button("LFS status").on_click(cx.listener(|s, _, _, cx| {
                        s.request(cx, |root| git::lfs_status(root).map(|value| (None, value)))
                    })))
                    .child(
                        button("Load .gitignore")
                            .on_click(cx.listener(|s, _, _, cx| s.load_ignore(cx))),
                    ),
            );
            page = page
                .child(
                    div()
                        .h(px(96.))
                        .bg(rgb(0x17232b))
                        .child(self.ignore_input.clone()),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            button("Review .gitignore")
                                .on_click(cx.listener(|s, _, _, cx| s.preview_ignore(cx))),
                        )
                        .child(
                            button("Apply reviewed ignore")
                                .on_click(cx.listener(|s, _, _, cx| s.save_ignore(cx))),
                        ),
                );
        }
        if let Some(review) = &self.review {
            page = page.child(
                div()
                    .id("git-operation-review")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(rgb(EDGE))
                    .p_3()
                    .font_family("Menlo")
                    .child(format!("{:?}   {}", review.operation, review.target))
                    .child(format!("Current branch   {}", review.branch))
                    .child(format!("Current HEAD     {}", review.head))
                    .child(format!("Target HEAD      {}", review.target_head))
                    .child(div().mt_3().child(review.summary.clone())),
            );
            if !self.busy {
                page = page.child(
                    button("Run reviewed operation")
                        .on_click(cx.listener(|s, _, _, cx| s.start(cx))),
                );
            }
        }
        page
    }
}
