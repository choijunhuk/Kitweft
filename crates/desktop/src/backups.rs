use super::{EDGE, MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::{
    backups::{self, Preview, Snapshot},
    usage_history,
};
use std::{io, path::PathBuf};

pub struct Backups {
    workspace: PathBuf,
    settings: Option<PathBuf>,
    snapshots: Vec<Snapshot>,
    selected_files: [bool; 3],
    private_file: Entity<TextInput>,
    include_private: bool,
    history_path: Entity<TextInput>,
    history_review: Option<usage_history::Review>,
    history_base: Option<std::sync::Arc<usage_history::Review>>,
    exchange_folder: Entity<TextInput>,
    sync_url: Entity<TextInput>,
    sync_enabled: bool,
    sync_token: bool,
    sync_review: Option<backups::webdav::Review>,
    chosen: Option<(String, Preview)>,
    diff_page: usize,
    status: String,
    busy: bool,
}

impl Backups {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let settings = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|home| PathBuf::from(home).join(".kitweft"));
        Self {
            workspace: root,
            settings,
            snapshots: Vec::new(),
            selected_files: [true, true, true],
            private_file: cx.new(|cx| TextInput::new(cx, "Private file")),
            include_private: false,
            history_path: cx.new(|cx| TextInput::new(cx, "History archive")),
            history_review: None,
            history_base: None,
            exchange_folder: cx.new(|cx| TextInput::new(cx, "Exchange folder")),
            sync_url: cx.new(|cx| TextInput::new(cx, "Sync URL")),
            sync_enabled: false,
            sync_token: false,
            sync_review: None,
            chosen: None,
            diff_page: 0,
            status: "Back up app settings on this device".into(),
            busy: false,
        }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    fn run(
        &mut self,
        cx: &mut Context<Self>,
        task: impl FnOnce(PathBuf) -> io::Result<(Vec<Snapshot>, String)> + Send + 'static,
    ) {
        if self.busy {
            return;
        }
        let Some(settings) = self.settings.clone() else {
            self.status = "User settings directory unavailable".into();
            cx.notify();
            return;
        };
        self.busy = true;
        self.sync_review = None;
        self.status = "Checking local settings…".into();
        cx.notify();
        let work = cx
            .background_executor()
            .spawn(async move { task(settings) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok((items, message)) => {
                        panel.snapshots = items;
                        panel.status = message;
                        panel.chosen = None;
                    }
                    Err(error) => panel.status = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_history(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.history_path.read(cx).is_composing() {
            return;
        }
        let path = PathBuf::from(self.history_path.read(cx).value().trim());
        let root = self.workspace.clone();
        self.history_review = None;
        let base = self.history_base.clone();
        self.run(cx, move |settings| {
            let view=usage_history::export_since(&settings.join("usage.sqlite"), &root, &path,base.as_deref())?;
            Ok((
                backups::list(&settings)?,
                format!(
                    "{} history exported · {} usage · {} decisions · {} runs · {} tests · {} workflow events · {}",
                    if view.incremental {"Incremental"} else {"Full private"},view.usage,view.decisions,view.runs,view.tests,view.events,
                    view.archive.display()
                ),
            ))
        });
    }
    fn review_history(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.history_path.read(cx).is_composing() {
            return;
        }
        self.history_review = None;
        let path = PathBuf::from(self.history_path.read(cx).value().trim());
        let root = self.workspace.clone();
        self.busy = true;
        self.status = "Reading private history…".into();
        cx.notify();
        let reviewed = path.clone();
        let work = cx
            .background_executor()
            .spawn(async move { usage_history::review(&reviewed, &root) });
        cx.spawn(async move |this,cx|{
            let result=work.await;
            let _=this.update(cx,|s,cx|{
                s.busy=false;
                let field=s.history_path.read(cx);
                if field.is_composing() || field.value().trim()!=path.to_string_lossy() {
                    s.status="History path changed · review again".into();
                }else{
                    s.status=match result{
                        Ok(view)=>{
                            let mode=if view.incremental {"incremental"} else {"full private"};
                            let message=format!("Review {mode} history · {} usage · {} decisions · {} runs · {} tests · {} workflow events · {}. Budgets and running processes stay untouched.",view.usage,view.decisions,view.runs,view.tests,view.events,view.archive.display());
                            s.history_review=Some(view);
                            message
                        }
                        Err(error)=>error.to_string(),
                    };
                }
                cx.notify();
            });
        }).detach();
    }
    fn restore_history(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.history_path.read(cx).is_composing() {
            return;
        }
        let Some(view) = self.history_review.take() else {
            return;
        };
        if self.history_path.read(cx).value().trim() != view.archive.to_string_lossy() {
            self.status = "History path changed · review again".into();
            cx.notify();
            return;
        }
        let root = self.workspace.clone();
        self.run(cx,move |settings| {
            let [usage,decisions,runs,tests,events]=usage_history::restore(&settings.join("usage.sqlite"),&root,&view)?;
            Ok((backups::list(&settings)?,format!("Added {usage} usage, {decisions} decisions, {runs} runs, {tests} tests and {events} workflow events. Existing rows and budgets retained.")))
        });
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.run(cx, |settings| {
            let items = backups::list(&settings)?;
            let summary = format!("{} local snapshots", items.len());
            Ok((items, summary))
        });
    }
    fn create(&mut self, cx: &mut Context<Self>) {
        let private_name = self.private_file.read(cx).value().trim().to_owned();
        let include_private = self.include_private;
        let mut names = ["groups.json", "last-workspace.json", "projects.json"]
            .into_iter()
            .enumerate()
            .filter_map(|(index, name)| self.selected_files[index].then_some(name.to_owned()))
            .collect::<Vec<_>>();
        self.run(cx, move |settings| {
            if include_private && !private_name.is_empty() {
                names.push(private_name);
            }
            let references = names.iter().map(String::as_str).collect::<Vec<_>>();
            let (created, reused) = backups::create_selected(&settings, &references)?;
            Ok((
                backups::list(&settings)?,
                format!(
                    "{} {} settings files in {}",
                    if reused { "Reused" } else { "Saved" },
                    created.files,
                    created.id
                ),
            ))
        });
    }
    fn create_shareable(&mut self, cx: &mut Context<Self>) {
        self.run(cx, |settings| {
            let created = backups::create_shareable(&settings)?;
            Ok((
                backups::list(&settings)?,
                format!(
                    "Saved {} shareable settings files in {}",
                    created.files, created.id
                ),
            ))
        });
    }
    fn exchange_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_none()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(button("Git / WebDAV").on_click(cx.listener(|s, _, _, cx| {
                        if !s.busy {
                            s.sync_enabled = !s.sync_enabled;
                            s.sync_review = None;
                            s.sync_token = false;
                            cx.notify();
                        }
                    })))
                    .child(super::locale::tr(if self.sync_enabled {
                        "HTTPS /ID.json or git+https://host/repo.git#ID"
                    } else {
                        "Exchange folder · existing absolute path"
                    })),
            )
            .when(!self.sync_enabled, |page| {
                page.child(
                    div()
                        .h(px(32.))
                        .bg(rgb(0x17232b))
                        .child(self.exchange_folder.clone()),
                )
                .child(
                    button("Exchange with folder")
                        .on_click(cx.listener(|panel, _, _, cx| panel.exchange(cx))),
                )
            })
            .when(self.sync_enabled, |page| {
                page.child(
                    div()
                        .h(px(32.))
                        .bg(rgb(0x17232b))
                        .child(self.sync_url.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            button(if self.sync_token {
                                "✓ Use saved authentication"
                            } else {
                                "Use saved authentication"
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                if !s.busy {
                                    s.sync_token = !s.sync_token;
                                    s.sync_review = None;
                                    cx.notify();
                                }
                            })),
                        )
                        .child(
                            button("Review upload")
                                .on_click(cx.listener(|s, _, _, cx| s.review_sync(true, cx))),
                        )
                        .child(
                            button("Review download")
                                .on_click(cx.listener(|s, _, _, cx| s.review_sync(false, cx))),
                        ),
                )
                .when_some(self.sync_review.as_ref(), |page, review| {
                    page.child(div().text_color(rgb(MINT)).child(review.summary()))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(
                                    button("Confirm transfer")
                                        .on_click(cx.listener(|s, _, _, cx| s.confirm_sync(cx))),
                                )
                                .child(button("Cancel").on_click(cx.listener(|s, _, _, cx| {
                                    s.sync_review = None;
                                    cx.notify();
                                }))),
                        )
                })
            })
    }
    fn review_sync(&mut self, upload: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.sync_review = None;
        let field = self.sync_url.read(cx);
        if field.is_composing() {
            return;
        }
        let Some(settings) = self.settings.clone() else {
            return;
        };
        let url = field.value().to_owned();
        let root = self.workspace.clone();
        let token = self.sync_token;
        self.busy = true;
        self.status = super::locale::tr("Checking local snapshot. No network request yet.").into();
        cx.notify();
        let work = cx
            .background_executor()
            .spawn(async move { backups::webdav::review(&root, &settings, &url, upload, token) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(review) => {
                        s.status.clear();
                        s.sync_review = Some(review);
                    }
                    Err(e) => s.status = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn confirm_sync(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.sync_url.read(cx).is_composing() {
            return;
        }
        let Some(review) = self.sync_review.take() else {
            return;
        };
        let url = self.sync_url.read(cx).value().to_owned();
        let token = self.sync_token;
        self.run(cx, move |settings| {
            let result = review.confirm(&settings, &url, token)?;
            Ok((backups::list(&settings)?, result))
        });
        self.status = super::locale::tr("Checking transfer…").into();
        cx.notify();
    }
    fn exchange(&mut self, cx: &mut Context<Self>) {
        let field = self.exchange_folder.read(cx);
        if field.is_composing() {
            return;
        }
        let path = field.value();
        if path.trim() != path || path.chars().any(char::is_control) {
            self.status = "Choose one absolute folder path".into();
            cx.notify();
            return;
        }
        let path = PathBuf::from(path);
        self.run(cx, move |settings| {
            let counts = backups::exchange(&settings, &path)?;
            Ok((
                backups::list(&settings)?,
                format!(
                    "Exchanged settings snapshots · {} exported · {} imported",
                    counts.exported, counts.imported
                ),
            ))
        });
    }
    fn preview(&mut self, id: String, name: &str, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(settings) = &self.settings else {
            return;
        };
        match backups::preview(settings, &id, name) {
            Ok(view) => {
                self.status = "Preview the change before restoring".into();
                self.diff_page = 0;
                self.chosen = Some((id, view));
            }
            Err(error) => {
                self.status = error.to_string();
                self.chosen = None;
            }
        }
        cx.notify();
    }
    fn restore(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some((id, preview)) = self.chosen.take() else {
            return;
        };
        self.run(cx, move |settings| {
            let recovery = backups::restore(&settings, &id, &preview)?;
            let message = recovery.map_or_else(
                || format!("Restored {} from {}", preview.file, id),
                |path| {
                    format!(
                        "Restored {} from {}. Previous contents saved at {}",
                        preview.file,
                        id,
                        path.display()
                    )
                },
            );
            Ok((backups::list(&settings)?, message))
        });
    }
}

impl Render for Backups {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut items = div()
            .id("backup-list")
            .overflow_y_scroll()
            .h(px(280.))
            .flex_none();
        for (index, snapshot) in self.snapshots.iter().enumerate() {
            let group = snapshot.id.clone();
            let bookmark = group.clone();
            let projects = group.clone();
            let private = group.clone();
            items = items.child(
                div()
                    .id(("backup", index))
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(EDGE))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("{}  ·  {} files", snapshot.id, snapshot.files)),
                    )
                    .child(
                        button("Groups").on_click(cx.listener(move |panel, _, _, cx| {
                            panel.preview(group.clone(), "groups.json", cx)
                        })),
                    )
                    .child(
                        button("Bookmark").on_click(cx.listener(move |panel, _, _, cx| {
                            panel.preview(bookmark.clone(), "last-workspace.json", cx)
                        })),
                    )
                    .child(
                        button("Projects").on_click(cx.listener(move |panel, _, _, cx| {
                            panel.preview(projects.clone(), "projects.json", cx)
                        })),
                    )
                    .child(
                        button("Private file").on_click(cx.listener(move |panel, _, _, cx| {
                            let name = panel.private_file.read(cx).value().trim().to_owned();
                            panel.preview(private.clone(), &name, cx)
                        })),
                    ),
            );
        }
        let mut page =
            div()
                .id("backups").overflow_y_scroll()
                .size_full()
                .flex()
                .flex_col()
                .p_5()
                .gap_3()
                .text_sm()
                .child(
                    div()
                        .text_lg()
                        .text_color(rgb(MINT))
                        .child(super::locale::tr("Local settings backups")),
                )
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .child(format!("Workspace · {}", self.workspace.display())),
                )
                .child(div().text_color(rgb(MUTED)).child(super::locale::tr("Local backups include groups, bookmarks and private project notes. Stored on this device.")))
                .child(div().flex().gap_2()
                    .child(button(if self.selected_files[0] { "✓ Groups" } else { "Groups" }).on_click(cx.listener(|s, _, _, cx| { s.selected_files[0] = !s.selected_files[0]; cx.notify(); })))
                    .child(button(if self.selected_files[1] { "✓ Editor paths" } else { "Editor paths" }).on_click(cx.listener(|s, _, _, cx| { s.selected_files[1] = !s.selected_files[1]; cx.notify(); })))
                    .child(button(if self.selected_files[2] { "✓ Projects + notes" } else { "Projects + notes" }).on_click(cx.listener(|s, _, _, cx| { s.selected_files[2] = !s.selected_files[2]; cx.notify(); }))))
                .child(div().text_color(rgb(MUTED)).child(super::locale::tr("Optional private JSON path, e.g. memory/global.json, workflows/build.json, return/<project-id>.json. Never shared.")))
                .child(div().h(px(32.)).bg(rgb(0x17232b)).child(self.private_file.clone()))
                .child(button(if self.include_private {"✓ Include private file"} else {"Include private file"}).on_click(cx.listener(|s,_,_,cx| {s.include_private = !s.include_private;cx.notify();})))
                .child(self.exchange_panel(cx))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            button("Refresh")
                                .on_click(cx.listener(|panel, _, _, cx| panel.refresh(cx))),
                        )
                        .child(
                            button("Back up now")
                                .on_click(cx.listener(|panel, _, _, cx| panel.create(cx))),
                        )
                        .child(button("Back up for sharing").on_click(cx.listener(|panel, _, _, cx| panel.create_shareable(cx)))),
                )
                .child(div().mt_3().text_color(rgb(MINT)).child(super::locale::tr("Private activity history")))
                .when_some(self.history_base.as_ref(),|page,base|page
                    .child(format!("Changes since {} · enter a new archive path",base.archive.display()))
                    .child(button("Clear backup base").on_click(cx.listener(|s,_,_,cx|{s.history_base=None;cx.notify();}))))
                .child(div().text_color(rgb(MUTED)).child(super::locale::tr("Absolute JSON archive path · export creates a new file · review before additive restore")))
                .child(div().h(px(32.)).bg(rgb(0x17232b)).child(self.history_path.clone()))
                .child(div().flex().gap_2()
                    .child(button("Export private history").on_click(cx.listener(|s,_,_,cx|s.export_history(cx))))
                    .child(button("Review history archive").on_click(cx.listener(|s,_,_,cx|s.review_history(cx))))
                    .when(self.history_review.as_ref().is_some_and(|r|r.can_be_base && self.history_path.read(cx).value().trim()==r.archive.to_string_lossy()),|row|row.child(button("Use as backup base").on_click(cx.listener(|s,_,_,cx|{
                        if !s.busy && !s.history_path.read(cx).is_composing() {
                            s.history_base=s.history_review.take().map(std::sync::Arc::new);
                            s.history_path.update(cx,|f,cx|f.set(String::new(),cx));
                            s.status.clear();cx.notify();
                        }
                    }))))
                    .when(self.history_review.is_some(),|row|row.child(button("Restore reviewed history").on_click(cx.listener(|s,_,_,cx|s.restore_history(cx))))))
                .child(div().text_color(rgb(MINT)).child(self.status.clone()))
                .child(items);
        if let Some((id, preview)) = &self.chosen {
            let pages = preview.differences.len().div_ceil(12).max(1);
            let current = self.diff_page.min(pages - 1);
            page = page.child(
                div()
                    .id("restore-preview")
                    .border_1()
                    .border_color(rgb(EDGE))
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(format!("Snapshot {} · {}", id, preview.file))
                    .child(format!("Current · {}", preview.before))
                    .child(format!("Restore · {}", preview.after))
                    .children(
                        preview
                            .differences
                            .iter()
                            .skip(current * 12)
                            .take(12)
                            .cloned(),
                    )
                    .when(pages > 1, |panel| {
                        panel.child(
                            div()
                                .flex()
                                .gap_2()
                                .when(current > 0, |row| {
                                    row.child(button("Previous page").id("backup-prev").on_click(
                                        cx.listener(|s, _, _, cx| {
                                            s.diff_page = s.diff_page.saturating_sub(1);
                                            cx.notify();
                                        }),
                                    ))
                                })
                                .child(format!("{} / {pages}", current + 1))
                                .when(current + 1 < pages, |row| {
                                    row.child(button("Next page").id("backup-next").on_click(
                                        cx.listener(|s, _, _, cx| {
                                            s.diff_page += 1;
                                            cx.notify();
                                        }),
                                    ))
                                }),
                        )
                    })
                    .child(div().text_color(rgb(MUTED)).child(super::locale::tr(
                        "Restoration is blocked if current settings changed after this preview.",
                    )))
                    .child(
                        button("Keep local settings").on_click(cx.listener(|s, _, _, cx| {
                            s.chosen = None;
                            s.status.clear();
                            cx.notify();
                        })),
                    )
                    .child(
                        button("Restore this file")
                            .on_click(cx.listener(|panel, _, _, cx| panel.restore(cx))),
                    ),
            );
        }
        page
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Backups {
    pub(super) fn test_review(&mut self, settings: PathBuf, id: String, cx: &mut Context<Self>) {
        self.settings = Some(settings);
        self.preview(id.clone(), "groups.json", cx);
        assert_eq!(self.chosen.as_ref().unwrap().1.differences.len(), 15);
        self.sync_enabled = true;
        self.sync_url.update(cx, |input, cx| {
            input.set(format!("https://backup.invalid/{id}.json"), cx)
        });
        self.review_sync(true, cx);
    }
    pub(super) fn test_changed_destination(&mut self, cx: &mut Context<Self>) {
        assert!(self.sync_review.is_some(), "{}", self.status);
        self.sync_url
            .update(cx, |input, cx| input.set(String::new(), cx));
        self.confirm_sync(cx);
    }
    pub(super) fn test_transfer_refused(&self) {
        assert!(self.sync_review.is_none());
        assert!(
            self.status
                .contains("Destination or authentication changed"),
            "{}",
            self.status
        );
    }
}
