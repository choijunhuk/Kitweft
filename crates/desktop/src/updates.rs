use super::{MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::updates::download::{self, Review};
use kitweft_core::updates::{self, Channel};
use std::path::PathBuf;

pub struct Updates {
    root: PathBuf,
    path: Entity<TextInput>,
    snapshot: Entity<TextInput>,
    repository: Entity<TextInput>,
    download_dir: Entity<TextInput>,
    release: Option<Review>,
    confirm_download: Option<(Review, PathBuf)>,
    recovery: Option<updates::RecoveryPlan>,
    channel: Channel,
    reviewed: Option<updates::Eligibility>,
    busy: bool,
    status: String,
}
impl Updates {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let repository = cx.new(|cx| TextInput::new(cx, "GitHub repository"));
        let download_dir = cx.new(|cx| TextInput::new(cx, "Download folder"));
        cx.observe(&repository, |panel, _, cx| {
            panel.release = None;
            panel.confirm_download = None;
            cx.notify();
        })
        .detach();
        cx.observe(&download_dir, |panel, _, cx| {
            panel.confirm_download = None;
            cx.notify();
        })
        .detach();
        Self {
            root,
            path: cx.new(|cx| TextInput::new(cx, "Archive path")),
            snapshot: cx.new(|cx| TextInput::new(cx, "Snapshot ID")),
            repository,
            download_dir,
            release: None,
            confirm_download: None,
            recovery: None,
            channel: Channel::Stable,
            reviewed: None,
            busy: false,
            status: "Choose a local preview archive and checksum file".into(),
        }
    }
    pub fn busy(&self) -> bool {
        self.busy
    }
    fn review_release(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.repository.read(cx).is_composing() {
            return;
        }
        let repository = self.repository.read(cx).value().trim().to_owned();
        self.release = None;
        self.confirm_download = None;
        self.busy = true;
        self.status = "Checking selected release…".into();
        let root = self.root.clone();
        let channel = self.channel;
        let selected = repository.clone();
        let job = cx
            .background_executor()
            .spawn(async move { download::check(&root, &selected, channel) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                if panel.channel != channel
                    || panel.repository.read(cx).is_composing()
                    || panel.repository.read(cx).value().trim() != repository
                {
                    panel.status = "Repository or channel changed. Review again.".into();
                } else {
                    match result {
                        Ok(Some(review)) => {
                            panel.status =
                                "Check the source and release details before downloading.".into();
                            panel.release = Some(review);
                        }
                        Ok(None) => {
                            panel.status = "No eligible release in the selected channel.".into()
                        }
                        Err(error) => panel.status = format!("Release lookup failed · {error}"),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn download(&mut self, cx: &mut Context<Self>) {
        if self.busy
            || self.repository.read(cx).is_composing()
            || self.download_dir.read(cx).is_composing()
        {
            return;
        }
        let Some(review) = self.release.as_ref() else {
            return;
        };
        if self.repository.read(cx).value().trim() != review.repository
            || self.channel != review.release.channel
        {
            self.release = None;
            self.confirm_download = None;
            self.status = "Repository or channel changed. Review again.".into();
            cx.notify();
            return;
        }
        let selected = PathBuf::from(self.download_dir.read(cx).value().trim());
        let folder = selected.canonicalize();
        if !selected.is_absolute()
            || folder.as_ref().is_err()
            || !folder.as_ref().is_ok_and(|folder| folder.is_dir())
        {
            self.confirm_download = None;
            self.status = "Choose an existing absolute downloads directory.".into();
            cx.notify();
            return;
        }
        let folder = folder.expect("checked directory");
        if self.confirm_download.as_ref() != Some(&(review.clone(), folder.clone())) {
            self.confirm_download = Some((review.clone(), folder.clone()));
            self.status = format!(
                "Confirm this exact release and download folder {}.",
                folder.display()
            );
            cx.notify();
            return;
        }
        let review = review.clone();
        self.confirm_download = None;
        self.release = None;
        self.busy = true;
        self.status = "Downloading reviewed archive…".into();
        let root = self.root.clone();
        let channel = self.channel;
        let repository = review.repository.clone();
        let destination = folder.clone();
        let job = cx
            .background_executor()
            .spawn(async move { download::fetch(&root, &review, &folder) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.status = match result {
                    Ok(path)
                        if panel.channel == channel
                            && !panel.repository.read(cx).is_composing()
                            && !panel.download_dir.read(cx).is_composing()
                            && panel.repository.read(cx).value().trim() == repository
                            && std::path::Path::new(panel.download_dir.read(cx).value().trim())
                                .canonicalize()
                                .ok()
                                .as_deref()
                                == Some(destination.as_path()) =>
                    {
                        panel
                            .path
                            .update(cx, |field, cx| field.set(path.display().to_string(), cx));
                        format!(
                            "Downloaded {} · verify the archive before installing.",
                            path.display()
                        )
                    }
                    Ok(path) => format!(
                        "Download finished at {}. Inputs changed, inspect it before continuing.",
                        path.display()
                    ),
                    Err(error) => format!(
                        "Download failed · {error}. Inspect the destination before retrying."
                    ),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn review_data(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        else {
            self.status = "User settings unavailable".into();
            cx.notify();
            return;
        };
        let settings = PathBuf::from(home).join(".kitweft");
        self.reviewed = None;
        self.busy = true;
        self.status = "Checking local data format…".into();
        let job = cx
            .background_executor()
            .spawn(async move { updates::eligibility(&settings) });
        cx.spawn(async move |this,cx| {
            let outcome = job.await;
            let _ = this.update(cx, |panel,cx| {
                panel.busy = false;
                panel.status = match outcome {
                    Ok(review) => { let message = format!("Supported settings: {}. Backup excludes: {}. Review before checkpoint.", review.included.join(", "), review.excluded.join(", ")); panel.reviewed = Some(review); message }
                    Err(error) => format!("Checkpoint unavailable · {error}"),
                };
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
    fn checkpoint(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(review) = self.reviewed.take() else {
            return;
        };
        let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        else {
            return;
        };
        let settings = PathBuf::from(home).join(".kitweft");
        self.busy = true;
        self.status = "Creating local safety checkpoint…".into();
        let job = cx
            .background_executor()
            .spawn(async move { updates::checkpoint(&settings, &review) });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.status = match outcome {
                    Ok(saved) => format!(
                        "{} checkpoint {} · {} files · exclusions: {}",
                        if saved.reused { "Reused" } else { "Created" },
                        saved.id,
                        saved.files,
                        saved.excluded.join(", ")
                    ),
                    Err(error) => format!("Checkpoint failed · {error}"),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn preview_recovery(&mut self, file: &'static str, cx: &mut Context<Self>) {
        if self.busy || self.snapshot.read(cx).is_composing() {
            return;
        }
        let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        else {
            return;
        };
        let settings = PathBuf::from(home).join(".kitweft");
        self.recovery = None;
        match updates::preview_recovery(&settings, self.snapshot.read(cx).value().trim(), file) {
            Ok(plan) => {
                self.status = format!(
                    "Review {} from {} · current {} · restore {}. Other files stay untouched.",
                    plan.preview.file, plan.id, plan.preview.before, plan.preview.after
                );
                self.recovery = Some(plan);
            }
            Err(error) => self.status = format!("Recovery preview failed · {error}"),
        }
        cx.notify();
    }
    fn restore_recovery(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(plan) = self.recovery.take() else {
            return;
        };
        if self.snapshot.read(cx).value().trim() != plan.id {
            self.status = "Snapshot ID changed. Preview again.".into();
            cx.notify();
            return;
        }
        let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        else {
            return;
        };
        let settings = PathBuf::from(home).join(".kitweft");
        self.busy = true;
        self.status = "Restoring reviewed settings file…".into();
        let job = cx
            .background_executor()
            .spawn(async move { updates::restore_recovery(&settings, &plan) });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.status = match outcome {
                    Ok(result) => format!(
                        "Restored {}. Previous data {}",
                        result.file,
                        result.previous.map_or_else(
                            || "was absent".into(),
                            |path| format!("saved at {}", path.display())
                        )
                    ),
                    Err(error) => format!("Restore refused · {error}. Review again."),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn inspect(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.path.read(cx).is_composing() {
            return;
        }
        let path = PathBuf::from(self.path.read(cx).value().trim());
        if !path.is_absolute() {
            self.status = "Choose an absolute archive path".into();
            cx.notify();
            return;
        }
        let channel = self.channel;
        self.busy = true;
        self.status = "Verifying local archive…".into();
        let job = cx
            .background_executor()
            .spawn(async move { updates::inspect(&path, channel) });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                panel.status = match outcome {
                    Ok(view) if panel.path.read(cx).value().trim()!=view.archive.to_string_lossy() || panel.path.read(cx).is_composing() => "Archive path changed. Verify again.".into(),
                    Ok(view) => format!(
                        "{} selected · local checksum and layout match · {} entries · SHA-256 {} · no install performed",
                        view.channel.label(),
                        view.entries,
                        view.sha256
                    ),
                    Err(error) => format!("Preview rejected · {error}"),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
impl Render for Updates {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut channels = div().flex().gap_2();
        for channel in [Channel::Stable, Channel::Beta, Channel::Nightly] {
            channels = channels.child(button(channel.label()).on_click(cx.listener(
                move |panel, _, _, cx| {
                    if panel.busy {
                        return;
                    }
                    panel.channel = channel;
                    panel.release = None;
                    panel.confirm_download = None;
                    panel.status = format!(
                        "{} channel selected. Choose a matching local archive.",
                        channel.label()
                    );
                    cx.notify();
                },
            )));
        }
        div()
            .size_full()
            .p_5()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_lg()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Local update preview")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(self.root.display().to_string()),
            )
            .child(channels)
            .child(div().mt_3().text_color(rgb(MINT)).child(super::locale::tr("GitHub release for this channel")))
            .child(super::locale::tr("Owner/repository · explicit trusted source"))
            .child(div().h(px(30.)).bg(rgb(0x17232b)).child(self.repository.clone()))
            .child(button("Review GitHub release").on_click(cx.listener(|panel,_,_,cx|panel.review_release(cx))))
            .when_some(self.release.as_ref(),|page,review|{
                let tag=&review.release;
                page.child(div().p_3().border_1().border_color(rgb(MINT))
                    .child(format!("{} · {} · {}",review.repository,tag.channel.label(),tag.version))
                    .child(format!("Account {} · Asset {} · {} bytes",review.account,tag.asset,review.size))
                    .child(format!("SHA-256 {}",tag.sha256))
                    .child(format!("Source {}",tag.url))
                    .child(format!("Release notes URL {}",review.notes))
                    .child(super::locale::tr("A checksum detects changed bytes. Verify the publisher before installation.")))
            })
            .child(super::locale::tr("Existing absolute downloads directory"))
            .child(div().h(px(30.)).bg(rgb(0x17232b)).child(self.download_dir.clone()))
            .when(self.release.is_some(),|page|page.child(
                button(if self.confirm_download.as_ref().is_some_and(|(review,_)|self.release.as_ref()==Some(review)){"Confirm download"}else{"Prepare download"})
                    .on_click(cx.listener(|panel,_,_,cx|panel.download(cx)))))
            .child(div().h(px(32.)).bg(rgb(0x17232b)).child(self.path.clone()))
            .child(
                button("Verify archive").on_click(cx.listener(|panel, _, _, cx| panel.inspect(cx))),
            )
            .child(
                button("Review local data format")
                    .on_click(cx.listener(|panel, _, _, cx| panel.review_data(cx))),
            )
            .when(self.reviewed.is_some(), |page| {
                page.child(
                    button("Create safety checkpoint")
                        .on_click(cx.listener(|panel, _, _, cx| panel.checkpoint(cx))),
                )
            })
            .child(
                div()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Restore one settings file from a local snapshot")),
            )
            .child(
                div()
                    .h(px(30.))
                    .bg(rgb(0x17232b))
                    .child(self.snapshot.clone()),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(button("Preview groups").on_click(
                        cx.listener(|panel, _, _, cx| panel.preview_recovery("groups.json", cx)),
                    ))
                    .child(button("Preview editor paths").on_click(cx.listener(
                        |panel, _, _, cx| panel.preview_recovery("last-workspace.json", cx),
                    )))
                    .child(button("Preview project notes").on_click(
                        cx.listener(|panel, _, _, cx| panel.preview_recovery("projects.json", cx)),
                    )),
            )
            .when(self.recovery.is_some(), |page| {
                page.child(
                    button("Confirm restore this file")
                        .on_click(cx.listener(|panel, _, _, cx| panel.restore_recovery(cx))),
                )
            })
            .child(self.status.clone())
    }
}
