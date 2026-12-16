use super::{MINT, MUTED, button, input::TextInput, locale};
use gpui::{prelude::*, *};
use kitweft_core::shared::{
    Comparison, Exchange, GitExchange, LiveSession, Resolution, SyncResult,
};
use std::{path::PathBuf, sync::Arc};

pub struct OpenRemote(pub kitweft_core::ssh::Review);
impl EventEmitter<OpenRemote> for Shared {}

struct Review {
    draft: String,
    plan: Resolution,
    choices: Vec<Option<bool>>,
}
struct Conflict {
    base: String,
    latest: LiveSession,
    review: Option<Review>,
}
impl Conflict {
    fn new(base: String, latest: LiveSession) -> Self {
        Self {
            base,
            latest,
            review: None,
        }
    }
}
struct Live {
    session: LiveSession,
    conflict: Option<Conflict>,
    in_flight: bool,
    paused: bool,
}

pub struct Shared {
    root: PathBuf,
    folder: Entity<TextInput>,
    file: Entity<TextInput>,
    git_path: Entity<TextInput>,
    git_branch: Entity<TextInput>,
    git_review: Option<Arc<GitExchange>>,
    git_lines: Vec<String>,
    preview: Option<Arc<Exchange>>,
    comparison: Option<Comparison>,
    busy: bool,
    note: String,
    editor: Entity<TextInput>,
    live: Option<Live>,
    loop_id: u64,
    confirm_replace: Option<(String, String, LiveSession)>,
    confirm_discard: Option<String>,
    ssh_destination: Entity<TextInput>,
    ssh_port: Entity<TextInput>,
    ssh_directory: Entity<TextInput>,
    ssh_review: Option<kitweft_core::ssh::Review>,
}
impl Shared {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| TextInput::new(cx, "Shared document"));
        cx.observe(&editor, |panel, _, cx| {
            panel.confirm_replace = None;
            panel.confirm_discard = None;
            cx.notify()
        })
        .detach();
        Self {
            root,
            folder: cx.new(|cx| TextInput::new(cx, "Absolute shared folder")),
            file: cx.new(|cx| TextInput::new(cx, "Project-relative file")),
            git_path: cx.new(|cx| TextInput::new(cx, "Bare repository path")),
            git_branch: cx.new(|cx| TextInput::new(cx, "Branch name")),
            git_review: None,
            git_lines: Vec::new(),
            preview: None,
            comparison: None,
            busy: false,
            note: "Only share reviewed files. Check both copies for secrets.".into(),
            editor,
            live: None,
            loop_id: 0,
            confirm_replace: None,
            confirm_discard: None,
            ssh_destination: cx.new(|cx| TextInput::new(cx, "SSH destination")),
            ssh_port: cx.new(|cx| {
                let mut field = TextInput::new(cx, "Port");
                field.set("22".into(), cx);
                field
            }),
            ssh_directory: cx.new(|cx| TextInput::new(cx, "Remote directory")),
            ssh_review: None,
        }
    }
    pub fn busy(&self, cx: &App) -> bool {
        self.busy
            || self.live.as_ref().is_some_and(|live| {
                live.session.writable()
                    && (self.editor.read(cx).is_composing()
                        || self.editor.read(cx).value() != live.session.text())
            })
            || self
                .live
                .as_ref()
                .is_some_and(|live| live.in_flight || live.conflict.is_some())
    }
    pub(super) fn pause(&mut self, cx: &mut Context<Self>) {
        self.ssh_review = None;
        self.loop_id = self.loop_id.wrapping_add(1);
        if let Some(live) = &mut self.live {
            live.paused = true;
            cx.notify();
        }
    }
    fn ssh_inputs(&self, cx: &App) -> Option<(String, String, String)> {
        let destination = self.ssh_destination.read(cx);
        let port = self.ssh_port.read(cx);
        let directory = self.ssh_directory.read(cx);
        if destination.is_composing() || port.is_composing() || directory.is_composing() {
            return None;
        }
        Some((
            destination.value().to_owned(),
            port.value().to_owned(),
            directory.value().to_owned(),
        ))
    }
    fn review_ssh(&mut self, cx: &mut Context<Self>) {
        self.ssh_review = None;
        let Some((destination, port, directory)) = self.ssh_inputs(cx) else {
            self.note = locale::tr("Finish typing before reviewing SSH").into();
            cx.notify();
            return;
        };
        match kitweft_core::ssh::Review::prepare(&self.root, &destination, &port, &directory) {
            Ok(review) => {
                self.note = locale::tr("Confirm the SSH target before connecting").into();
                self.ssh_review = Some(review);
            }
            Err(error) => self.note = error.to_string(),
        }
        cx.notify();
    }
    fn connect_ssh(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.ssh_review.take() else {
            return;
        };
        let Some((destination, port, directory)) = self.ssh_inputs(cx) else {
            self.note = locale::tr("Finish typing before reviewing SSH").into();
            cx.notify();
            return;
        };
        if !review.matches(&destination, &port, &directory) {
            self.note = locale::tr("SSH target changed. Review again").into();
        } else {
            cx.emit(OpenRemote(review));
            self.note = locale::tr("SSH connection requested").into();
        }
        cx.notify();
    }
    fn join_live(&mut self, write: bool, cx: &mut Context<Self>) {
        if self.busy(cx)
            || self.live.is_some()
            || self.folder.read(cx).is_composing()
            || self.file.read(cx).is_composing()
        {
            return;
        }
        let Some(review) = self.preview.clone() else {
            return;
        };
        self.loop_id = self.loop_id.wrapping_add(1);
        let loop_id = self.loop_id;
        if review.remote.is_none() {
            self.note = "Shared copy must exist before joining".into();
            cx.notify();
            return;
        }
        let root = self.root.clone();
        let folder = PathBuf::from(self.folder.read(cx).value());
        let file = PathBuf::from(self.file.read(cx).value());
        self.busy = true;
        let job = cx.background_executor().spawn(async move {
            let fresh = Exchange::preview(&root, &folder, &file)?;
            if !review.same_target(&fresh)
                || fresh.local != review.local
                || fresh.remote != review.remote
            {
                return Err(std::io::Error::other(
                    "File changed. Compare again before joining",
                ));
            }
            LiveSession::join(&fresh, write)
        });
        cx.spawn(async move |this,cx|{
            let result=job.await;
            let _=this.update(cx,|panel,cx|{
                panel.busy=false;
                if panel.loop_id != loop_id {
                    panel.note="Live join paused before opening the document".into();
                    cx.notify();
                    return;
                }
                match result {
                    Ok(session)=>{
                        panel.editor.update(cx,|input,cx|input.set(session.text().to_owned(),cx));
                        panel.live=Some(Live{session,conflict:None,in_flight:false,paused:false});
                        panel.note=if write {"Live editor joined · edits publish automatically while connected. Local file changes only after Save to project."}
                                   else {"Live viewer joined · shared changes refresh automatically."}.into();
                        panel.watch_live(cx);
                    }
                    Err(error)=>panel.note=error.to_string(),
                }
                cx.notify();
            });
        }).detach();
    }
    fn watch_live(&self, cx: &mut Context<Self>) {
        let loop_id = self.loop_id;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(750))
                    .await;
                if !this
                    .update(cx, |panel, cx| {
                        panel.loop_id == loop_id && panel.tick_live(cx)
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }
    fn tick_live(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(live) = &mut self.live else {
            return false;
        };
        if live.paused {
            return false;
        }
        if live.in_flight || live.conflict.is_some() || self.editor.read(cx).is_composing() {
            return true;
        }
        let base = live.session.clone();
        let draft = self.editor.read(cx).value().to_owned();
        live.in_flight = true;
        let job = cx
            .background_executor()
            .spawn(async move { base.sync(&draft).map(|result| (draft, result)) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                let Some(live) = &mut panel.live else { return };
                live.in_flight = false;
                match result {
                    Ok((submitted, SyncResult::Synced(latest))) => {
                        let current = panel.editor.read(cx).value().to_owned();
                        if panel.editor.read(cx).is_composing() && latest.text()!=submitted {
                            panel.confirm_replace=None;live.conflict=Some(Conflict::new(submitted,latest));
                            panel.note="Input composition finished after the shared file changed. Review both versions.".into();
                            cx.notify();
                            return;
                        }
                        let rebased = if current == submitted {
                            Some(latest.text().to_owned())
                        } else {
                            LiveSession::rebase(&submitted, &current, latest.text())
                        };
                        match rebased {
                            Some(text) => {
                                live.session=latest;
                                if current != text && !panel.editor.read(cx).is_composing() {
                                    panel.editor.update(cx, |input, cx| input.sync_shared(text, cx));
                                }
                                panel.note = "Shared file synchronized".into();
                            }
                            None => {
                                live.conflict = Some(Conflict::new(submitted,latest));
                                panel.confirm_replace=None;
                                panel.note =
                                    "Local typing overlaps a shared change. Review both versions."
                                        .into();
                            }
                        }
                    }
                    Ok((_, SyncResult::Conflict(latest))) => {
                        live.conflict = Some(Conflict::new(live.session.text().to_owned(),latest));
                        panel.confirm_replace=None;
                        panel.note =
                            "Shared file changed at the same position. Review both versions."
                                .into();
                    }
                    Err(error) => {
                        live.paused = true;
                        panel.note = format!("Connection paused · {error}. Draft retained.");
                    }
                }
                cx.notify();
            });
        })
        .detach();
        true
    }
    fn review_hunks(&mut self, cx: &mut Context<Self>) {
        let Some(live) = &mut self.live else { return };
        let Some(conflict) = &live.conflict else {
            return;
        };
        if live.in_flight || !live.session.writable() || self.editor.read(cx).is_composing() {
            return;
        }
        let draft = self.editor.read(cx).value().to_owned();
        let base = conflict.base.clone();
        let remote = conflict.latest.clone();
        self.confirm_replace = None;
        live.in_flight = true;
        let job = cx.background_executor().spawn(async move {
            let plan = Resolution::build(&base, &draft, remote.text());
            (draft, plan, remote)
        });
        cx.spawn(async move |this, cx| {
            let (draft, plan, remote) = job.await;
            let _ = this.update(cx, |s, cx| {
                let Some(live) = &mut s.live else { return };
                live.in_flight = false;
                let Some(conflict) = &mut live.conflict else {
                    return;
                };
                if conflict.latest.text() != remote.text()
                    || s.editor.read(cx).is_composing()
                    || s.editor.read(cx).value() != draft
                {
                    s.note = locale::tr("Draft changed. Compare again.").into();
                } else if let Some(plan) = plan {
                    let choices = vec![None; plan.hunks().len()];
                    conflict.review = Some(Review {
                        draft,
                        plan,
                        choices,
                    });
                    s.note = locale::tr(
                        "Choose a side for each conflict, then review the complete result.",
                    )
                    .into();
                } else {
                    s.note = locale::tr("Comparison too large. Review the complete copies.").into();
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn choose_hunk(&mut self, index: usize, remote: bool, cx: &mut Context<Self>) {
        let Some(live) = &mut self.live else { return };
        if live.in_flight || self.editor.read(cx).is_composing() {
            return;
        }
        let Some(review) = live.conflict.as_mut().and_then(|c| c.review.as_mut()) else {
            return;
        };
        if self.editor.read(cx).value() != review.draft {
            return;
        }
        if let Some(slot) = review.choices.get_mut(index) {
            *slot = Some(remote);
            self.confirm_replace = None;
            cx.notify();
        }
    }
    fn preview_resolution(&mut self, whole: Option<bool>, cx: &mut Context<Self>) {
        let Some(live) = &self.live else { return };
        let Some(conflict) = &live.conflict else {
            return;
        };
        if live.in_flight || self.editor.read(cx).is_composing() || !live.session.writable() {
            return;
        }
        let draft = self.editor.read(cx).value();
        let selected = match whole {
            Some(true) => Some(conflict.latest.text().to_owned()),
            Some(false) => Some(draft.to_owned()),
            None => conflict
                .review
                .as_ref()
                .filter(|r| r.draft == draft)
                .and_then(|r| r.plan.finish(&r.choices)),
        };
        self.confirm_discard = None;
        self.confirm_replace =
            selected.map(|result| (draft.to_owned(), result, conflict.latest.clone()));
        self.note = locale::tr(if self.confirm_replace.is_some() {
            "Check the complete result before applying"
        } else {
            "Choose all conflicts or compare again"
        })
        .into();
        cx.notify();
    }
    fn apply_resolution(&mut self, cx: &mut Context<Self>) {
        let Some(live) = &mut self.live else { return };
        let Some(conflict) = &live.conflict else {
            return;
        };
        if live.in_flight || self.editor.read(cx).is_composing() || !live.session.writable() {
            return;
        }
        let Some((draft, result, remote)) = self.confirm_replace.take() else {
            return;
        };
        if conflict.latest.text() != remote.text() || self.editor.read(cx).value() != draft {
            self.note = locale::tr("Draft changed. Compare again.").into();
            cx.notify();
            return;
        }
        live.in_flight = true;
        let job = cx
            .background_executor()
            .spawn(async move { remote.apply_review(&result) });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |s, cx| {
                let Some(live) = &mut s.live else { return };
                live.in_flight = false;
                match outcome {
                    Ok(SyncResult::Synced(latest)) => {
                        let input = s.editor.read(cx);
                        if input.value() == draft && !input.is_composing() {
                            let text = latest.text().to_owned();
                            s.editor.update(cx, |field, cx| field.sync_shared(text, cx));
                            live.conflict = None;
                            s.note =
                                locale::tr("Resolution applied. Project file unchanged.").into();
                        } else {
                            live.conflict = Some(Conflict::new(draft, latest.clone()));
                            s.note = locale::tr("Draft changed. Compare again.").into();
                        }
                        live.session = latest;
                    }
                    Ok(SyncResult::Conflict(latest)) => {
                        if let Some(conflict) = &mut live.conflict {
                            conflict.latest = latest;
                            conflict.review = None;
                        }
                        s.note =
                            locale::tr("Shared file changed again. Your draft was kept.").into();
                    }
                    Err(error) => {
                        s.note = error.to_string();
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn conflict_panel(&self, conflict: &Conflict, cx: &mut Context<Self>) -> impl IntoElement {
        use locale::tr;
        let mut panel =
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_color(rgb(0xffbc87))
                        .child(tr("Live editing conflict · publishing paused")),
                )
                .child(
                    div()
                        .id("live-remote-conflict")
                        .max_h(px(160.))
                        .overflow_y_scroll()
                        .child(
                            div()
                                .text_color(rgb(MINT))
                                .child(tr("Shared copy at review")),
                        )
                        .child(div().child(conflict.latest.text().to_owned())),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            button("Compare conflicts")
                                .on_click(cx.listener(|s, _, _, cx| s.review_hunks(cx))),
                        )
                        .child(button("Preview whole shared copy").on_click(
                            cx.listener(|s, _, _, cx| s.preview_resolution(Some(true), cx)),
                        ))
                        .child(button("Preview whole draft").on_click(
                            cx.listener(|s, _, _, cx| s.preview_resolution(Some(false), cx)),
                        )),
                );
        if let Some(review) = &conflict.review
            && self.editor.read(cx).value() == review.draft
        {
            for (index, hunk) in review.plan.hunks().iter().enumerate() {
                let choice = review.choices[index];
                let mut block = div()
                    .id(("live-conflict", index))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .child(format!(
                        "{} {} · {} {}",
                        tr("Conflict"),
                        index + 1,
                        tr("Line"),
                        hunk.start_line
                    ));
                for (column, (name, text)) in [
                    ("Original", &hunk.base),
                    ("Draft alternative", &hunk.local),
                    ("Peer alternative", &hunk.remote),
                ]
                .into_iter()
                .enumerate()
                {
                    block = block
                        .child(div().text_color(rgb(MUTED)).child(tr(name)))
                        .child(
                            div()
                                .id(("live-side", column))
                                .max_h(px(112.))
                                .overflow_y_scroll()
                                .font_family("Menlo")
                                .child(if text.is_empty() {
                                    tr("Empty").to_owned()
                                } else {
                                    text.clone()
                                }),
                        );
                }
                panel = panel.child(
                    block.child(
                        div()
                            .flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                button("Use my change")
                                    .when(choice == Some(false), |d| d.text_color(rgb(MINT)))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.choose_hunk(index, false, cx)
                                    })),
                            )
                            .child(
                                button("Use peer change")
                                    .when(choice == Some(true), |d| d.text_color(rgb(MINT)))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.choose_hunk(index, true, cx)
                                    })),
                            )
                            .child(tr(match choice {
                                Some(true) => "Peer selected",
                                Some(false) => "Draft selected",
                                None => "No choice yet",
                            })),
                    ),
                );
            }
            if review.choices.iter().all(Option::is_some) {
                panel = panel.child(
                    button("Preview combined changes")
                        .on_click(cx.listener(|s, _, _, cx| s.preview_resolution(None, cx))),
                );
            }
        }
        if let Some((draft, result, reviewed)) = &self.confirm_replace
            && reviewed.text() == conflict.latest.text()
            && self.editor.read(cx).value() == draft
        {
            panel = panel
                .child(div().text_color(rgb(MINT)).child(tr("Complete result")))
                .child(
                    div()
                        .id("live-final-text")
                        .max_h(px(260.))
                        .overflow_y_scroll()
                        .child(result.clone()),
                )
                .child(
                    button(if result == conflict.latest.text() {
                        "Confirm replacing my draft"
                    } else {
                        "Confirm publishing reviewed result"
                    })
                    .on_click(cx.listener(|s, _, _, cx| s.apply_resolution(cx))),
                );
        }
        panel
    }
    fn resume_live(&mut self, cx: &mut Context<Self>) {
        if let Some(live) = &mut self.live {
            if !live.paused || live.in_flight || live.conflict.is_some() {
                return;
            }
            live.paused = false;
            self.loop_id = self.loop_id.wrapping_add(1);
            self.note = "Reconnecting to shared file".into();
            self.tick_live(cx);
            self.watch_live(cx);
            cx.notify();
        }
    }
    fn save_local(&mut self, cx: &mut Context<Self>) {
        let Some(live) = &mut self.live else { return };
        if !live.session.writable()
            || live.in_flight
            || live.conflict.is_some()
            || self.editor.read(cx).value() != live.session.text()
            || self.editor.read(cx).is_composing()
        {
            return;
        }
        let session = live.session.clone();
        live.in_flight = true;
        let job = cx
            .background_executor()
            .spawn(async move { session.save_local() });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                if let Some(live) = &mut panel.live {
                    live.in_flight = false;
                    match result {
                        Ok(saved) => {
                            live.session = saved;
                            panel.note = "Shared version saved to project".into();
                        }
                        Err(error) => panel.note = format!("Project file unchanged · {error}"),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn leave_live(&mut self, cx: &mut Context<Self>) {
        if self.live.as_ref().is_some_and(|live| {
            live.in_flight
                || live.conflict.is_some()
                || (live.session.writable()
                    && (self.editor.read(cx).is_composing()
                        || self.editor.read(cx).value() != live.session.text()))
        }) {
            return;
        }
        self.live = None;
        self.loop_id = self.loop_id.wrapping_add(1);
        self.confirm_replace = None;
        self.confirm_discard = None;
        self.note = "Live session left".into();
        cx.notify();
    }
    fn discard_live(&mut self, cx: &mut Context<Self>) {
        let Some(live) = &self.live else { return };
        if live.in_flight || self.editor.read(cx).is_composing() {
            return;
        }
        let current = self.editor.read(cx).value().to_owned();
        if self.confirm_discard.as_deref() != Some(current.as_str()) {
            self.confirm_discard = Some(current);
            self.note = "Confirm discarding this exact draft and leaving the live session".into();
            cx.notify();
            return;
        }
        self.live = None;
        self.loop_id = self.loop_id.wrapping_add(1);
        self.confirm_discard = None;
        self.confirm_replace = None;
        self.note = "Live draft discarded by confirmation".into();
        cx.notify();
    }
    fn git_exchange(&mut self, publish: bool, cx: &mut Context<Self>) {
        if self.busy
            || self.git_path.read(cx).is_composing()
            || self.git_branch.read(cx).is_composing()
        {
            return;
        }
        let root = self.root.clone();
        let bare = PathBuf::from(self.git_path.read(cx).value());
        let branch = self.git_branch.read(cx).value().to_owned();
        let prior = if publish {
            self.git_review.take()
        } else {
            None
        };
        if !publish {
            self.git_lines.clear();
        }
        self.busy = true;
        self.note = if publish {
            "Publishing reviewed commits to local bare Git…"
        } else {
            "Inspecting local bare Git…"
        }
        .into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            if publish {
                let review =
                    prior.ok_or_else(|| std::io::Error::other("Review Git exchange first"))?;
                if review.bare != bare.canonicalize()?
                    || review.branch != branch
                    || review.local != root.canonicalize()?
                {
                    return Err(std::io::Error::other(
                        "Git selection changed · review again",
                    ));
                }
                review.publish()?;
                Ok::<_, std::io::Error>(None)
            } else {
                GitExchange::preview(&root, &bare, &branch).map(|r| Some(Arc::new(r)))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(Some(review)) => {
                        s.git_lines = vec![
                            format!(
                                "{} commits · {} changed paths",
                                review.commits,
                                review.changed_paths.len()
                            ),
                            format!("Local {}", review.commit),
                            format!(
                                "Shared {}",
                                review.previous.as_deref().unwrap_or("(new branch)")
                            ),
                        ];
                        s.git_lines
                            .extend(review.changed_paths.iter().map(|p| format!("  {p}")));
                        s.note =
                            "Review every path before publishing the whole commit history".into();
                        s.git_review = Some(review);
                    }
                    Ok(None) => {
                        s.git_lines.clear();
                        s.note =
                            "Local bare Git branch updated · no network destination used".into();
                    }
                    Err(e) => {
                        s.git_review = None;
                        s.git_lines.clear();
                        s.note = format!("Git exchange refused · {e}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn run(&mut self, action: Option<bool>, cx: &mut Context<Self>) {
        if self.live.is_some()
            || self.busy
            || self.folder.read(cx).is_composing()
            || self.file.read(cx).is_composing()
        {
            return;
        }
        let root = self.root.clone();
        let folder = PathBuf::from(self.folder.read(cx).value());
        let file = PathBuf::from(self.file.read(cx).value());
        let prior = self.preview.take();
        self.comparison = None;
        self.busy = true;
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            if let Some(publish) = action {
                let check = prior.ok_or_else(|| std::io::Error::other("Preview required"))?;
                let fresh = Exchange::preview(&root, &folder, &file)?;
                if !check.same_target(&fresh) {
                    return Err(std::io::Error::other("Selection changed. Preview again."));
                }
                check.apply(publish)?;
            }
            let pair = Exchange::preview(&root, &folder, &file)?;
            let comparison = pair.comparison();
            Ok::<_, std::io::Error>((pair, comparison))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Err(e) => s.note = e.to_string(),
                    Ok((pair, comparison)) => {
                        s.comparison = Some(comparison);
                        s.note = if action.is_some() {
                            "File synchronized · reopen local editors to see changes"
                        } else {
                            "Review the complete source and destination before replacing a file"
                        }
                        .into();
                        s.preview = Some(Arc::new(pair));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
impl Render for Shared {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div()
            .id("share")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .p_4()
            .gap_2()
            .text_sm()
            .when(self.live.is_none(),|d|{
                d.child(div().text_color(rgb(MINT)).child(locale::tr("Remote SSH terminal")))
                    .child(div().text_color(rgb(MUTED)).child(locale::tr("Uses an existing trusted OpenSSH host. No password prompt, forwarding or automatic reconnect. Typed commands run remotely.")))
                    .child(div().flex().gap_2()
                        .child(div().flex_1().child(locale::tr("User and host")).child(div().h(px(28.)).bg(rgb(0x17232b)).child(self.ssh_destination.clone())))
                        .child(div().w(px(76.)).child(locale::tr("SSH port")).child(div().h(px(28.)).bg(rgb(0x17232b)).child(self.ssh_port.clone()))))
                    .child(locale::tr("Absolute remote POSIX path"))
                    .child(div().h(px(28.)).bg(rgb(0x17232b)).child(self.ssh_directory.clone()))
                    .child(button("Review SSH target").on_click(cx.listener(|s,_,_,cx|s.review_ssh(cx))))
                    .when_some(self.ssh_review.as_ref(),|d,review|d.child(
                        div().p_3().border_1().border_color(rgb(MINT))
                            .child(review.label())
                            .child(button("Connect reviewed SSH target").on_click(cx.listener(|s,_,_,cx|s.connect_ssh(cx)))
                    )))
            })
            .child(div().text_color(rgb(MINT)).child(super::locale::tr("Shared document")))
            .when(self.live.is_none(), |d| {
                d.child(super::locale::tr("Absolute shared folder"))
                    .child(
                        div()
                            .h(px(28.))
                            .bg(rgb(0x17232b))
                            .child(self.folder.clone()),
                    )
                    .child(super::locale::tr("Relative path · existing directories only"))
                    .child(div().h(px(28.)).bg(rgb(0x17232b)).child(self.file.clone()))
                    .child(button("Compare").on_click(cx.listener(|s, _, _, cx| s.run(None, cx))))
            })
            .child(div().text_color(rgb(MUTED)).child(self.note.clone()));
        if let Some(live) = &self.live {
            page = page
                .child(format!(
                    "Shared path · {}",
                    live.session.shared_path().display()
                ))
                .child(div().mt_3().text_color(rgb(MINT)).child(locale::tr(
                    if live.session.writable() {
                        "Live editor · text changes publish automatically to the shared folder"
                    } else {
                        "Live viewer · shared text refreshes automatically"
                    },
                )))
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(format!("File · {}", live.session.relative().display())),
                )
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(locale::tr(if live.paused {
                            "Connection paused"
                        } else {
                            "Connected"
                        })),
                );
            if live.session.writable() {
                page = page.child(
                    div()
                        .h(px(220.))
                        .bg(rgb(0x17232b))
                        .child(self.editor.clone()),
                );
            } else {
                page = page.child(
                    div()
                        .id("live-read-only")
                        .h(px(220.))
                        .overflow_y_scroll()
                        .child(live.session.text().to_owned()),
                );
            }
            if let Some(conflict) = &live.conflict {
                page = page.child(self.conflict_panel(conflict, cx));
            }
            page = page.child(
                div()
                    .flex()
                    .gap_2()
                    .when(!live.paused && live.conflict.is_none(), |d| {
                        d.child(
                            button("Pause live sync")
                                .on_click(cx.listener(|s, _, _, cx| s.pause(cx))),
                        )
                    })
                    .when(live.paused && live.conflict.is_none(), |d| {
                        d.child(
                            button("Reconnect")
                                .on_click(cx.listener(|s, _, _, cx| s.resume_live(cx))),
                        )
                    })
                    .when(
                        self.editor.read(cx).value() == live.session.text()
                            && !live.in_flight
                            && live.conflict.is_none(),
                        |d| {
                            d.when(live.session.writable(), |d| {
                                d.child(
                                    button("Save synced version to project")
                                        .on_click(cx.listener(|s, _, _, cx| s.save_local(cx))),
                                )
                            })
                            .child(
                                button("Leave live session")
                                    .on_click(cx.listener(|s, _, _, cx| s.leave_live(cx))),
                            )
                        },
                    ),
            );
            if !live.in_flight
                && (live.conflict.is_some()
                    || (live.session.writable()
                        && self.editor.read(cx).value() != live.session.text()))
            {
                page = page.child(
                    button(
                        if self.confirm_discard.as_deref() == Some(self.editor.read(cx).value()) {
                            "Confirm discard live draft"
                        } else {
                            "Discard draft and leave"
                        },
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.discard_live(cx))),
                );
            }
            return page;
        }
        if let (Some(view), Some(comparison)) = (&self.preview, &self.comparison) {
            page = page.child(div().text_color(rgb(MINT)).child(format!(
                "{} differing lines{}{} · review before applying",
                comparison.changed,
                if comparison.shared_missing {
                    " · shared file absent"
                } else {
                    ""
                },
                if comparison.changed > comparison.lines.len() {
                    " · first 100 shown"
                } else {
                    ""
                }
            )));
            let mut differences = div()
                .id("shared-differences")
                .h(px(135.))
                .overflow_y_scroll();
            for line in &comparison.lines {
                differences = differences.child(
                    div()
                        .flex()
                        .gap_3()
                        .border_b_1()
                        .border_color(rgb(0x26343d))
                        .child(
                            div()
                                .w(px(45.))
                                .text_color(rgb(MUTED))
                                .child(line.number.to_string()),
                        )
                        .child(div().flex_1().min_w_0().child(format!(
                            "Local  {}",
                            line.local.as_deref().unwrap_or("— no line —")
                        )))
                        .child(div().flex_1().min_w_0().child(format!(
                            "Shared  {}",
                            line.shared.as_deref().unwrap_or("— no line —")
                        ))),
                );
            }
            page = page.child(differences);
            if view.remote.is_some() {
                page=page.child(div().text_color(rgb(0xffbc87)).child(locale::tr(
                    "Live editing starts from the shared copy and publishes edits automatically. Only join trusted folders."
                )));
                page = page.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            button("Join live viewer")
                                .on_click(cx.listener(|s, _, _, cx| s.join_live(false, cx))),
                        )
                        .child(
                            button("Join live editor")
                                .on_click(cx.listener(|s, _, _, cx| s.join_live(true, cx))),
                        ),
                );
            }
            page = page
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("local-text")
                                .overflow_y_scroll()
                                .flex_1()
                                .child(format!("Local\n{}", view.local)),
                        )
                        .child(div().id("remote-text").overflow_y_scroll().flex_1().child(
                            format!("Shared\n{}", view.remote.as_deref().unwrap_or("(absent)")),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            button("Replace shared copy")
                                .on_click(cx.listener(|s, _, _, cx| s.run(Some(true), cx))),
                        )
                        .when(view.remote.is_some(), |d| {
                            d.child(
                                button("Replace local copy")
                                    .on_click(cx.listener(|s, _, _, cx| s.run(Some(false), cx))),
                            )
                        }),
                );
        }
        page = page
            .child(div().mt_4().text_color(rgb(MINT)).child(super::locale::tr(
                "Reviewed Git exchange · local bare repository only",
            )))
            .child(super::locale::tr("Existing absolute bare Git folder"))
            .child(
                div()
                    .h(px(28.))
                    .bg(rgb(0x17232b))
                    .child(self.git_path.clone()),
            )
            .child(super::locale::tr("Branch name"))
            .child(
                div()
                    .h(px(28.))
                    .bg(rgb(0x17232b))
                    .child(self.git_branch.clone()),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("Review local Git exchange")
                            .on_click(cx.listener(|s, _, _, cx| s.git_exchange(false, cx))),
                    )
                    .child(
                        button("Publish reviewed to local bare Git")
                            .on_click(cx.listener(|s, _, _, cx| s.git_exchange(true, cx))),
                    ),
            );
        for line in &self.git_lines {
            page = page.child(div().text_sm().child(line.clone()));
        }
        page
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Shared {
    pub(super) fn fixture_wait(&self) -> bool {
        self.busy || self.live.as_ref().is_some_and(|live| live.in_flight)
    }
    pub(super) fn fixture_ssh_connect(&mut self, port: u16, cx: &mut Context<Self>) {
        self.ssh_destination
            .update(cx, |i, cx| i.set("fixture@127.0.0.1".into(), cx));
        self.ssh_port
            .update(cx, |i, cx| i.set(port.to_string(), cx));
        self.ssh_directory
            .update(cx, |i, cx| i.set("/workspace".into(), cx));
        self.review_ssh(cx);
        assert!(self.ssh_review.is_some(), "{}", self.note);
        self.connect_ssh(cx);
    }
    pub(super) fn fixture_ssh_stale_target(&mut self, cx: &mut Context<Self>) {
        self.ssh_destination
            .update(cx, |field, cx| field.set("fixture@127.0.0.1".into(), cx));
        self.ssh_port
            .update(cx, |field, cx| field.set("2222".into(), cx));
        self.ssh_directory
            .update(cx, |field, cx| field.set("/workspace".into(), cx));
        self.review_ssh(cx);
        assert!(
            self.ssh_review
                .as_ref()
                .is_some_and(|review| review.matches("fixture@127.0.0.1", "2222", "/workspace")),
            "{}",
            self.note
        );
        self.ssh_port
            .update(cx, |field, cx| field.set("2223".into(), cx));
        self.connect_ssh(cx);
        assert!(
            self.ssh_review.is_none()
                && self.note == locale::tr("SSH target changed. Review again"),
            "{}",
            self.note
        );
    }
    pub(super) fn fixture_received_peer(&self, cx: &App) -> bool {
        self.editor.read(cx).value() == "peer edit\n" && !self.fixture_wait()
    }
    pub(super) fn fixture_hunks(
        &mut self,
        step: u8,
        folder: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        const LOCAL: &str = "내 머리\r\n가\r\n중간\r\n다\r\nend\r\n";
        const PEER: &str = "start\r\n나\r\n중간\r\n라\r\n첫 꼬리\r\n";
        const UPDATED: &str = "start\r\n나\r\n중간\r\n라\r\n새 꼬리\r\n";
        const COMBINED: &str = "내 머리\r\n가\r\n중간\r\n라\r\n새 꼬리\r\n";
        let file = folder.join("example.txt");
        match step {
            0 | 1 => self.fixture_live(step, folder, cx),
            2 => {
                self.pause(cx);
                self.editor.update(cx, |f, cx| f.set(LOCAL.into(), cx));
                std::fs::write(&file, PEER).unwrap();
                self.resume_live(cx);
            }
            3 | 6 => {
                let conflict = self
                    .live
                    .as_ref()
                    .unwrap()
                    .conflict
                    .as_ref()
                    .expect(&self.note);
                let expected = if step == 3 { PEER } else { UPDATED };
                assert_eq!(conflict.latest.text(), expected);
                assert_eq!(std::fs::read_to_string(&file).unwrap(), expected);
                assert_eq!(self.editor.read(cx).value(), LOCAL);
                assert!(self.confirm_replace.is_none());
                self.review_hunks(cx);
            }
            4 | 7 => {
                let review = self
                    .live
                    .as_ref()
                    .unwrap()
                    .conflict
                    .as_ref()
                    .unwrap()
                    .review
                    .as_ref()
                    .expect(&self.note);
                assert_eq!(review.plan.hunks().len(), 2);
                self.choose_hunk(0, false, cx);
                self.preview_resolution(None, cx);
                assert!(self.confirm_replace.is_none());
                self.choose_hunk(1, true, cx);
                self.preview_resolution(None, cx);
                assert!(self.confirm_replace.is_some());
                if step == 7 {
                    assert_eq!(self.confirm_replace.as_ref().unwrap().1, COMBINED);
                }
            }
            5 | 8 => {
                if step == 5 {
                    std::fs::write(&file, UPDATED).unwrap();
                }
                self.apply_resolution(cx);
                assert!(self.fixture_wait());
            }
            9 => {
                assert!(
                    self.live.as_ref().unwrap().conflict.is_none(),
                    "{}",
                    self.note
                );
                assert_eq!(self.editor.read(cx).value(), COMBINED);
                assert_eq!(std::fs::read_to_string(&file).unwrap(), COMBINED);
                assert_eq!(
                    std::fs::read_to_string(self.root.join("example.txt")).unwrap(),
                    "local\n"
                );
                self.leave_live(cx);
                assert!(self.live.is_none());
            }
            _ => unreachable!(),
        }
    }
    pub(super) fn fixture_live(
        &mut self,
        step: u8,
        folder: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        match step {
            0 => {
                self.folder
                    .update(cx, |field, cx| field.set(folder.display().to_string(), cx));
                self.file
                    .update(cx, |field, cx| field.set("example.txt".into(), cx));
                self.run(None, cx);
            }
            1 => {
                assert!(
                    self.preview.as_ref().is_some_and(|p| p.remote.is_some()),
                    "{}",
                    self.note
                );
                self.join_live(true, cx);
            }
            2 => {
                assert!(
                    self.live
                        .as_ref()
                        .is_some_and(|live| live.session.writable()),
                    "{}",
                    self.note
                );
                assert!(self.live.as_ref().unwrap().paused);
                assert!(self.fixture_received_peer(cx));
                self.editor
                    .update(cx, |field, cx| field.set("collaborative edit\n".into(), cx));
                assert!(self.busy(cx));
                assert!(!self.tick_live(cx));
                self.leave_live(cx);
                assert!(self.live.is_some());
                assert_eq!(
                    std::fs::read_to_string(folder.join("example.txt")).unwrap(),
                    "peer edit\n"
                );
                self.resume_live(cx);
            }
            3 => {
                assert!(
                    self.live
                        .as_ref()
                        .is_some_and(|live| live.session.text() == "collaborative edit\n"),
                    "{}",
                    self.note
                );
                assert_eq!(
                    std::fs::read_to_string(folder.join("example.txt")).unwrap(),
                    "collaborative edit\n"
                );
                assert_eq!(
                    std::fs::read_to_string(self.root.join("example.txt")).unwrap(),
                    "local\n"
                );
                self.save_local(cx);
            }
            4 => {
                assert_eq!(
                    std::fs::read_to_string(self.root.join("example.txt")).unwrap(),
                    "collaborative edit\n"
                );
                self.leave_live(cx);
                assert!(self.live.is_none());
            }
            _ => panic!("fixture step"),
        }
    }
}
