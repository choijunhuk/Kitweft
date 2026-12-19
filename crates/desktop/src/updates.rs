use super::locale::tr;
use super::{MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::updates::download::{self, Review};
use kitweft_core::updates::{
    self, Channel,
    installer::{self, LocalReview, SavedCopy},
};
use std::path::PathBuf;

fn install_prefix() -> std::io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| std::io::Error::other("Missing user directory"))?;
    Ok(home.canonicalize()?.join("KitweftPreview"))
}

enum PackageSource {
    Archive(PathBuf),
    Saved(SavedCopy),
}

pub struct Updates {
    saved_copies: Vec<SavedCopy>,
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
    installation: Option<(LocalReview, updates::Eligibility)>,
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
            installation: None,
            saved_copies: Vec::new(),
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
    fn list_copies(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.installation.is_some() {
            return;
        }
        self.busy = true;
        self.saved_copies.clear();
        self.status = tr("Checking selected package…").into();
        let job = cx
            .background_executor()
            .spawn(async { installer::saved_copies(&install_prefix()?) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(rows) => {
                        s.status = tr(if rows.is_empty() {
                            "No saved versions found."
                        } else {
                            "Choose a copy to verify before restoring."
                        })
                        .into();
                        s.saved_copies = rows;
                    }
                    Err(e) => s.status = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pick_package(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.installation.is_some() {
            return;
        }
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Choose app archive").into()),
        });
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let answer = choice.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match answer {
                    Ok(Ok(Some(paths))) if paths.len() == 1 => {
                        panel.review_package(PackageSource::Archive(paths[0].clone()), cx)
                    }
                    Ok(Err(e)) => panel.status = e.to_string(),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn review_package(&mut self, source: PackageSource, cx: &mut Context<Self>) {
        if self.busy || self.installation.is_some() {
            return;
        }
        self.busy = true;
        self.confirm_download = None;
        self.status = tr("Checking selected package…").into();
        let channel = self.channel;
        let job = cx.background_executor().spawn(async move {
            let prefix = install_prefix()?;
            let plan = match source {
                PackageSource::Saved(copy) => copy.review(&prefix)?,
                PackageSource::Archive(path) => LocalReview::install(&prefix, &path, channel)?,
            };
            let data = updates::inspect_settings(&kitweft_core::usage::Ledger::settings_dir()?)?;
            Ok::<_, std::io::Error>((plan, data))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(review) => {
                        s.installation = Some(review);
                        s.status.clear();
                    }
                    Err(e) => s.status = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cancel_package(&mut self, cx: &mut Context<Self>) {
        self.installation = None;
        self.status = tr("Cancelled. No program was started.").into();
        cx.notify();
    }

    fn confirm_package(&mut self, backup: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some((plan, data)) = self.installation.take() else {
            return;
        };
        self.saved_copies.clear();
        let active = plan.prefix().join("current");
        self.busy = true;
        self.status = tr("Applying reviewed change…").into();
        let job = cx.background_executor().spawn(async move {
            let mut checkpoint = None;
            let result = (|| {
                let settings = kitweft_core::usage::Ledger::settings_dir()?;
                if backup {
                    checkpoint = Some(updates::checkpoint(&settings, &data)?.id);
                } else if updates::inspect_settings(&settings)? != data {
                    return Err(std::io::Error::other("Settings changed. Review again."));
                }
                plan.confirm()
            })();
            (result, checkpoint)
        });
        cx.spawn(async move |this, cx| {
            let (result, checkpoint) = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.status = match result {
                    Ok(previous) => {
                        let mut text = format!("{} · {}", tr("Installed files"), active.display());
                        if let Some(saved) = previous {
                            text.push_str(&format!(
                                "\n{} · {}",
                                tr("Previous version"),
                                saved.display()
                            ));
                        }
                        text
                    }
                    Err(e) => format!("{} · {e}", tr("Could not apply this change")),
                };
                if let Some(id) = checkpoint {
                    s.status
                        .push_str(&format!("\n{} · {id}", tr("Settings checkpoint")));
                    if !s.snapshot.read(cx).is_composing() && s.snapshot.read(cx).value().is_empty()
                    {
                        s.snapshot.update(cx, |field, cx| field.set(id, cx));
                    }
                }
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
        if let Some((review, data)) = &self.installation {
            return div()
                .id("install-review")
                .size_full()
                .overflow_y_scroll()
                .p_5()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_lg()
                        .text_color(rgb(MINT))
                        .child(tr(if review.is_rollback() {
                            "Restore saved version"
                        } else {
                            "Install local preview"
                        })),
                )
                .child(format!("{} · {:?}", tr("Source"), review.source()))
                .child(format!(
                    "{} · {:?}",
                    tr("Installed files"),
                    review.prefix().join("current")
                ))
                .child(format!(
                    "{} · {}",
                    tr(if review.is_rollback() {
                        "Receipt SHA-256"
                    } else {
                        "Archive SHA-256"
                    }),
                    review.sha256()
                ))
                .child(tr(
                    "A checksum detects changed bytes. Verify the publisher before installation.",
                ))
                .when(review.replaces_current(), |d| {
                    d.child(tr(
                        "Close installed copies and services. The previous version will be saved.",
                    ))
                })
                .when(!data.included.is_empty(), |d| {
                    d.child(format!(
                        "{} · {}",
                        tr("Settings checkpoint"),
                        data.included.join(", ")
                    ))
                    .child(format!(
                        "{} · {}",
                        tr("Not included"),
                        data.excluded.join(", ")
                    ))
                })
                .when(data.included.is_empty(), |d| {
                    d.child(tr("No settings files to back up."))
                })
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .flex_wrap()
                        .child(button("Cancel").on_click(cx.listener(|s, _, _, cx| {
                            s.cancel_package(cx);
                        })))
                        .child(
                            button(if !data.included.is_empty() {
                                "Apply without backup"
                            } else if review.is_rollback() {
                                "Confirm rollback"
                            } else {
                                "Confirm installation"
                            })
                            .on_click(cx.listener(|s, _, _, cx| s.confirm_package(false, cx))),
                        )
                        .when(!data.included.is_empty(), |d| {
                            d.child(
                                button("Back up and apply").bg(rgb(0x275447)).on_click(
                                    cx.listener(|s, _, _, cx| s.confirm_package(true, cx)),
                                ),
                            )
                        }),
                );
        }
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
        div().id("updates-panel").overflow_y_scroll()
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
            .child(tr("Keep the matching .sha256 file beside your archive. Installation does not start the app."))
            .child(div().flex().flex_wrap().gap_2().flex_none()
                .child(button("Choose app archive").on_click(cx.listener(|s,_,_,cx|s.pick_package(cx))))
                .child(button("Saved versions").on_click(cx.listener(|s,_,_,cx|s.list_copies(cx)))))
            .child(div().flex_none().text_sm().text_color(rgb(MINT)).child(self.status.clone()))
            .when(!self.saved_copies.is_empty(),|d|d.child(div().id("saved-versions").max_h(px(175.)).flex_none().overflow_y_scroll()
                .children(self.saved_copies.iter().enumerate().map(|(index,copy)|{
                    let row=copy.clone();
                    div().flex().items_center().gap_2().py_1()
                        .child(div().flex_1().child(format!("{} · SHA-256 {}…",copy.saved_utc,&copy.archive_sha256[..12])))
                        .child(button("Review version").id(("review-saved",index)).on_click(cx.listener(move|s,_,_,cx|s.review_package(PackageSource::Saved(row.clone()),cx))))
                }))))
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
    }
}

#[cfg(all(test, feature = "window-test"))]
impl Updates {
    #[allow(dead_code)] // Called by the separate native window test harness.
    pub(super) fn fixture_package(
        &mut self,
        step: usize,
        home: &std::path::Path,
        archive: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        let prefix = home.join("KitweftPreview");
        let path = archive.to_owned();
        match step {
            0 => self.review_package(PackageSource::Archive(path), cx),
            1 => {
                assert_eq!(
                    self.installation.as_ref().expect(&self.status).0.prefix(),
                    prefix
                );
                self.cancel_package(cx);
                self.confirm_package(false, cx);
                assert!(!prefix.exists() && !self.busy);
                self.review_package(PackageSource::Archive(path), cx);
            }
            4 => {
                assert!(self.installation.is_some());
                std::fs::write(home.join(".kitweft/groups.json"), "{ }").unwrap();
                self.confirm_package(false, cx);
            }
            5 => {
                assert!(self.status.contains("Settings changed"), "{}", self.status);
                assert!(self.snapshot.read(cx).value().is_empty());
                assert!(
                    !std::fs::read_dir(&prefix)
                        .unwrap()
                        .flatten()
                        .any(|item| item.file_name().to_string_lossy().starts_with("saved-"))
                );
                updates::installer::apply(&prefix, updates::installer::Action::Verify).unwrap();
                self.review_package(PackageSource::Archive(path), cx);
            }
            2 | 6 | 9 => {
                let (review, data) = self.installation.as_ref().expect(&self.status);
                assert_eq!(review.is_rollback(), step == 9);
                assert_eq!(review.replaces_current(), step != 2);
                if step == 6 {
                    assert!(data.included.contains(&"groups.json"));
                }
                self.confirm_package(step == 6, cx);
            }
            3 => {
                std::fs::create_dir_all(home.join(".kitweft")).unwrap();
                std::fs::write(home.join(".kitweft/groups.json"), "{}").unwrap();
                updates::installer::apply(&prefix, updates::installer::Action::Verify).unwrap();
                self.review_package(PackageSource::Archive(path), cx);
            }
            7 => {
                let id = self.snapshot.read(cx).value();
                assert!(!id.is_empty(), "{}", self.status);
                assert!(
                    home.join(".kitweft/backups")
                        .join(format!("{id}.json"))
                        .is_file()
                );
                self.list_copies(cx);
            }
            8 => {
                assert_eq!(self.saved_copies.len(), 1, "{}", self.status);
                self.review_package(PackageSource::Saved(self.saved_copies[0].clone()), cx);
            }
            _ => {
                assert!(
                    self.status.contains(&prefix.display().to_string()),
                    "{}",
                    self.status
                );
                updates::installer::apply(&prefix, updates::installer::Action::Verify).unwrap();
            }
        }
    }
}
