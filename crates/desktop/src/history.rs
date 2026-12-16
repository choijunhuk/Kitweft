use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::history::{self as git, Commit, Overview, Stash};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone)]
enum View {
    Overview,
    Save(Arc<git::StashReview>),
    Commit(Commit, String),
    Stash(Stash, String),
}

pub struct History {
    root: PathBuf,
    data: Option<Arc<Overview>>,
    view: View,
    tag: Entity<TextInput>,
    message: String,
    busy: bool,
    confirm_stash: Option<String>,
}
impl History {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            root,
            data: None,
            view: View::Overview,
            tag: cx.new(|cx| TextInput::new(cx, "Tag name")),
            message: "Load Git history when needed".into(),
            busy: false,
            confirm_stash: None,
        }
    }
    pub fn busy(&self) -> bool {
        self.busy
    }
    fn work(
        &mut self,
        cx: &mut Context<Self>,
        task: impl FnOnce(&Path) -> Result<(View, Option<Arc<Overview>>, String), String>
        + Send
        + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.message = "Reading Git…".into();
        cx.notify();
        let root = self.root.clone();
        let handle = cx.background_executor().spawn(async move { task(&root) });
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok((view, data, message)) => {
                        s.view = view;
                        if let Some(data) = data {
                            s.data = Some(data)
                        }
                        s.message = message;
                    }
                    Err(err) => s.message = err,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn load(&mut self, cx: &mut Context<Self>) {
        self.confirm_stash = None;
        self.work(cx, |root| {
            Ok((
                View::Overview,
                Some(Arc::new(git::load(root)?)),
                "History refreshed".into(),
            ))
        });
    }
    fn commit(&mut self, id: String, cx: &mut Context<Self>) {
        let data = self.data.clone();
        self.work(cx, move |root| {
            let commit = data
                .as_ref()
                .and_then(|d| d.commits.iter().find(|v| v.id == id))
                .ok_or("Commit changed. Refresh first")?
                .clone();
            let detail = git::commit_detail(root, &id)?;
            Ok((View::Commit(commit, detail), None, "Commit details".into()))
        });
    }
    fn stash(&mut self, id: String, cx: &mut Context<Self>) {
        self.confirm_stash = None;
        let data = self.data.clone();
        self.work(cx, move |root| {
            let stash = data
                .as_ref()
                .and_then(|d| d.stashes.iter().find(|v| v.id == id))
                .ok_or("Stash changed. Refresh first")?
                .clone();
            let detail = git::stash_detail(root, &id)?;
            Ok((
                View::Stash(stash, detail),
                None,
                "Review stash before applying".into(),
            ))
        });
    }
    fn tag(&mut self, cx: &mut Context<Self>) {
        let name = self.tag.read(cx).value().trim().to_owned();
        if self.tag.read(cx).is_composing() {
            return;
        }
        let View::Commit(commit, _) = &self.view else {
            return;
        };
        let id = commit.id.clone();
        self.work(cx, move |root| {
            git::create_tag(root, &name, &id)?;
            Ok((
                View::Overview,
                Some(Arc::new(git::load(root)?)),
                format!("Tag {name} created"),
            ))
        });
    }
    fn review_save(&mut self, cx: &mut Context<Self>) {
        self.confirm_stash = None;
        self.work(cx, |root| {
            Ok((
                View::Save(Arc::new(git::review_stash(root)?)),
                None,
                "Review tracked changes before stashing.".into(),
            ))
        });
    }
    fn save(&mut self, cx: &mut Context<Self>) {
        let View::Save(review) = &self.view else {
            return;
        };
        let review = review.clone();
        self.work(cx, move |root| {
            let id = git::create_stash(root, &review)?;
            let data =
                git::load(root).map_err(|e| format!("Saved stash {id}. Refresh history · {e}"))?;
            Ok((
                View::Overview,
                Some(Arc::new(data)),
                format!("Saved tracked changes · {id}"),
            ))
        });
    }
    fn apply(&mut self, cx: &mut Context<Self>) {
        let View::Stash(stash, _) = &self.view else {
            return;
        };
        let id = stash.id.clone();
        if self.confirm_stash.as_deref() != Some(&id) {
            self.confirm_stash = Some(id);
            self.message="Confirm applying this stash to a clean working tree. The stash will remain available.".into();
            cx.notify();
            return;
        }
        self.confirm_stash = None;
        self.work(cx, move |root| {
            let applied=git::apply_stash(root,&id);
            let state=git::load(root)?;
            let message=match applied{
                Ok(())=>"Stash applied. Source stash retained.".into(),
                Err(e)=>format!("Apply stopped · {e}. Working tree may have changed. Review Git status and resolve conflicts."),
            };
            Ok((View::Overview,Some(Arc::new(state)),message))
        });
    }
}
impl Render for History {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div()
            .id("history")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x11161c))
            .p_4()
            .gap_3()
            .text_sm()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(
                        button("Refresh history").on_click(cx.listener(|s, _, _, cx| s.load(cx))),
                    )
                    .when(!self.busy && !matches!(self.view, View::Save(_)), |d| {
                        d.child(
                            button("Review stash")
                                .on_click(cx.listener(|s, _, _, cx| s.review_save(cx))),
                        )
                    })
                    .child(div().text_color(rgb(MUTED)).child(self.message.clone())),
            );
        let mut body = div()
            .id("history-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .text_color(rgb(0xd3dae5));
        match &self.view {
            View::Save(review) => {
                body=body.child(super::locale::tr("Stash saved tracked changes and reset them to HEAD. Untracked files and unsaved editor text are excluded."));
                for (label, patch) in [
                    ("Staged changes", &review.staged),
                    ("Unstaged changes", &review.unstaged),
                ] {
                    if !patch.is_empty() {
                        body = body
                            .child(
                                div()
                                    .mt_3()
                                    .text_color(rgb(MINT))
                                    .child(super::locale::tr(label)),
                            )
                            .child(div().font_family("Menlo").child(patch.clone()));
                    }
                }
            }
            View::Overview => {
                if let Some(data) = &self.data {
                    if data.conflict {
                        body =
                            body.child(div().text_color(rgb(0xffa38f)).child(super::locale::tr(
                                "Resolve Git index conflicts before applying a stash.",
                            )));
                    }
                    body = body.child(
                        div()
                            .text_color(rgb(MINT))
                            .child(format!("Commits · {}", data.commits.len())),
                    );
                    for (i, commit) in data.commits.iter().enumerate() {
                        let id = commit.id.clone();
                        let name = format!(
                            "{}   {}   {}",
                            &id[..id.len().min(8)],
                            commit.date,
                            commit.subject
                        );
                        body = body.child(
                            div()
                                .id(("commit", i))
                                .cursor_pointer()
                                .border_b_1()
                                .border_color(rgb(EDGE))
                                .p_2()
                                .child(name)
                                .on_click(cx.listener(move |s, _, _, cx| s.commit(id.clone(), cx))),
                        );
                    }
                    body = body.child(
                        div()
                            .mt_4()
                            .text_color(rgb(MINT))
                            .child(format!("Stashes · {}", data.stashes.len())),
                    );
                    for (i, stash) in data.stashes.iter().enumerate() {
                        let id = stash.id.clone();
                        body = body.child(
                            div()
                                .id(("stash", i))
                                .cursor_pointer()
                                .p_2()
                                .child(stash.subject.clone())
                                .on_click(cx.listener(move |s, _, _, cx| s.stash(id.clone(), cx))),
                        );
                    }
                    body = body.child(
                        div()
                            .mt_4()
                            .text_color(rgb(MINT))
                            .child(format!("Tags · {}", data.tags.len())),
                    );
                    for tag in &data.tags {
                        body = body.child(div().child(format!(
                            "{}   {}",
                            tag.name,
                            &tag.id[..tag.id.len().min(8)]
                        )));
                    }
                    body = body.child(div().mt_4().font_family("Menlo").child(data.graph.clone()));
                }
            }
            View::Commit(commit, detail) => {
                body = body
                    .child(
                        div()
                            .text_color(rgb(MINT))
                            .child(format!("{}  {}", commit.id, commit.subject)),
                    )
                    .child(div().mt_3().font_family("Menlo").child(detail.clone()));
            }
            View::Stash(stash, detail) => {
                body = body
                    .child(
                        div()
                            .text_color(rgb(MINT))
                            .child(format!("{}  {}", stash.id, stash.subject)),
                    )
                    .child(div().mt_3().font_family("Menlo").child(detail.clone()));
            }
        }
        page = page.child(body);
        if !self.busy {
            match &self.view {
                View::Overview => {}
                View::Save(_) => {
                    page = page.child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button("Confirm stash")
                                    .on_click(cx.listener(|s, _, _, cx| s.save(cx))),
                            )
                            .child(
                                button("Cancel").on_click(cx.listener(|s, _, _, cx| s.load(cx))),
                            ),
                    );
                }
                View::Commit(..) => {
                    page = page.child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .bg(rgb(0x17232b))
                                    .h(px(30.))
                                    .child(self.tag.clone()),
                            )
                            .child(
                                button("Create tag").on_click(cx.listener(|s, _, _, cx| s.tag(cx))),
                            ),
                    )
                }
                View::Stash(..) => {
                    page = page.child(
                        button(if self.confirm_stash.is_some() {
                            "Confirm apply"
                        } else {
                            "Apply stash"
                        })
                        .on_click(cx.listener(|s, _, _, cx| s.apply(cx))),
                    )
                }
            }
        }
        page
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl History {
    pub(super) fn fixture_stash(&mut self, step: u8, cx: &mut Context<Self>) {
        assert!(!self.busy);
        let file = self.root.join("example.txt");
        match step {
            0 => self.review_save(cx),
            1 => {
                assert!(matches!(self.view, View::Save(_)), "{}", self.message);
                assert_eq!(std::fs::read_to_string(&file).unwrap(), "draft");
                assert!(git::load(&self.root).unwrap().stashes.is_empty());
                self.save(cx);
            }
            2 => {
                assert_eq!(
                    std::fs::read_to_string(&file).unwrap(),
                    "base",
                    "{}",
                    self.message
                );
                let id = self.data.as_ref().unwrap().stashes[0].id.clone();
                self.stash(id, cx);
            }
            3 => {
                assert!(matches!(self.view, View::Stash(..)), "{}", self.message);
                self.apply(cx);
                assert!(!self.busy && self.confirm_stash.is_some());
                assert_eq!(std::fs::read_to_string(&file).unwrap(), "base");
                self.apply(cx);
            }
            _ => {
                assert_eq!(
                    std::fs::read_to_string(&file).unwrap(),
                    "draft",
                    "{}",
                    self.message
                );
                assert_eq!(self.data.as_ref().unwrap().stashes.len(), 1);
            }
        }
    }
}
