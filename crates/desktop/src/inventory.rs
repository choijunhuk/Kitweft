use super::{MINT, MUTED, button, input::TextInput};
use gpui::{prelude::*, *};
use kitweft_core::inventory::{
    self, Entry, Kind, Library, Package,
    pins::{Review, Undo},
};
use std::{fs, path::PathBuf};
#[derive(Clone, Debug)]
pub struct AttachPackage(pub Package);
type PinSelection = (Kind, String, Option<String>);
enum Preview {
    Local(PathBuf, String),
    GitHub(inventory::github::Review),
}
pub struct Inventory {
    root: PathBuf,
    rows: Vec<Entry>,
    packages: Vec<Package>,
    name: Entity<TextInput>,
    version: Entity<TextInput>,
    role: Entity<TextInput>,
    source: Entity<TextInput>,
    file: Entity<TextInput>,
    query: Entity<TextInput>,
    pin_file: Entity<TextInput>,
    pin_review: Option<(Review, String, Option<PinSelection>)>,
    pin_undo: Option<Undo>,
    kind: Kind,
    reviewed: Option<Preview>,
    remove_confirm: Option<(Kind, String, String, Option<String>)>,
    busy: bool,
    status: String,
}
impl Inventory {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            root,
            rows: vec![],
            packages: vec![],
            name: cx.new(|cx| TextInput::new(cx, "Name")),
            version: cx.new(|cx| TextInput::new(cx, "Version")),
            role: cx.new(|cx| TextInput::new(cx, "Role scope, blank for project")),
            source: cx.new(|cx| TextInput::new(cx, "Provenance label")),
            file: cx.new(|cx| TextInput::new(cx, "Local file or GitHub Markdown permalink")),
            query: cx.new(|cx| TextInput::new(cx, "Search local packages")),
            pin_file: cx.new(|cx| TextInput::new(cx, "Managed selection file")),
            pin_review: None,
            pin_undo: None,
            kind: Kind::Skill,
            reviewed: None,
            remove_confirm: None,
            busy: false,
            status: "Inspect local declarations or manage reviewed text in Kitweft storage".into(),
        }
    }
    pub fn busy(&self) -> bool {
        self.busy
    }
    fn library(&self) -> std::io::Result<Library> {
        Library::local(&self.root)
    }
    fn value(field: &Entity<TextInput>, cx: &App) -> String {
        field.read(cx).value().trim().to_owned()
    }
    fn role_value(&self, cx: &App) -> Option<String> {
        let value = Self::value(&self.role, cx);
        (!value.is_empty()).then_some(value)
    }
    fn load(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        else {
            self.status = "No user folder".into();
            cx.notify();
            return;
        };
        self.busy = true;
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { inventory::scan(&root, &PathBuf::from(home)) });
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match outcome {
                    Ok(list) => {
                        s.status = format!(
                            "{} declarations · {} skipped",
                            list.entries.len(),
                            list.skipped
                        );
                        s.rows = list.entries
                    }
                    Err(e) => s.status = e.to_string(),
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify();
    }
    fn github_package(&self, cx: &App) -> Option<Package> {
        if [&self.name, &self.version, &self.role, &self.file]
            .iter()
            .any(|f| f.read(cx).is_composing())
        {
            return None;
        }
        Some(Package {
            kind: self.kind.clone(),
            name: Self::value(&self.name, cx),
            version: Self::value(&self.version, cx),
            role: self.role_value(cx),
            source: Self::value(&self.file, cx),
            current: false,
        })
    }
    fn preview_github(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(package) = self.github_package(cx) else {
            self.status = super::locale::tr("Finish typing first").into();
            cx.notify();
            return;
        };
        self.busy = true;
        self.reviewed = None;
        self.status = super::locale::tr("Reading GitHub Markdown…").into();
        let root = self.root.clone();
        let task = cx
            .background_executor()
            .spawn(async move { Library::local(&root)?.review_github(package) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(review) if panel.github_package(cx).as_ref() == Some(review.package()) => {
                        panel.reviewed = Some(Preview::GitHub(review));
                        panel.status =
                            super::locale::tr("Review untrusted text before installing locally")
                                .into();
                    }
                    Ok(_) => {
                        panel.status = super::locale::tr("Package changed. Preview again.").into()
                    }
                    Err(e) => panel.status = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn preview(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.file.read(cx).is_composing() {
            return;
        }
        let path = PathBuf::from(Self::value(&self.file, cx));
        let result = (|| -> std::io::Result<String> {
            let meta = path.symlink_metadata()?;
            if !meta.is_file() || meta.len() > 128 * 1024 {
                return Err(std::io::Error::other("Expected small regular text file"));
            }
            let text = fs::read_to_string(&path)?;
            if text.len() > 128 * 1024 || text.contains('\0') {
                return Err(std::io::Error::other("Invalid text package"));
            }
            Ok(text)
        })();
        match result {
            Ok(text) => {
                self.status = "Review all text before installing. Nothing is activated.".into();
                self.reviewed = Some(Preview::Local(path, text))
            }
            Err(e) => {
                self.status = e.to_string();
                self.reviewed = None
            }
        }
        cx.notify();
    }
    fn manage(&mut self, action: u8, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if [
            &self.name,
            &self.version,
            &self.role,
            &self.source,
            &self.file,
            &self.query,
        ]
        .iter()
        .any(|f| f.read(cx).is_composing())
        {
            self.status = "Finish input first".into();
            cx.notify();
            return;
        }
        let name = Self::value(&self.name, cx);
        let version = Self::value(&self.version, cx);
        let role = self.role_value(cx);
        let kind = self.kind.clone();
        let result = (|| -> std::io::Result<()> {
            let lib = self.library()?;
            match action {
                0 => {
                    let preview = self
                        .reviewed
                        .as_ref()
                        .ok_or_else(|| std::io::Error::other("Preview source first"))?;
                    let (path, text) = match preview {
                        Preview::Local(path, text) => (path, text),
                        Preview::GitHub(review) => {
                            let package = self
                                .github_package(cx)
                                .ok_or_else(|| std::io::Error::other("Finish typing first"))?;
                            return lib.install_github(review, &package);
                        }
                    };
                    let selected_file = Self::value(&self.file, cx);
                    if path != std::path::Path::new(&selected_file) {
                        return Err(std::io::Error::other("Source path changed. Preview again"));
                    }
                    lib.install(
                        &Package {
                            kind,
                            name,
                            version,
                            role,
                            source: Self::value(&self.source, cx),
                            current: false,
                        },
                        path,
                        text,
                    )
                }
                1 => lib.select(&kind, &name, role.as_deref(), &version),
                2 => {
                    if self.remove_confirm.as_ref()
                        != Some(&(kind.clone(), name.clone(), version.clone(), role.clone()))
                    {
                        self.remove_confirm =
                            Some((kind.clone(), name.clone(), version.clone(), role.clone()));
                        return Err(std::io::Error::other(
                            "Press Remove again to deactivate selected package",
                        ));
                    }
                    lib.remove(&kind, &name, role.as_deref(), &version)
                }
                _ => Ok(()),
            }
        })();
        if action == 0 && result.is_ok() {
            self.reviewed = None;
        }
        if action != 2 || result.is_ok() {
            self.remove_confirm = None
        }
        self.status = result
            .map(|_| {
                match action {
                    0 => "Version installed locally · no external activation",
                    1 => "Version selected locally",
                    _ => "Package deactivated · version history retained",
                }
                .into()
            })
            .unwrap_or_else(|e| e.to_string());
        self.pin_review = None;
        cx.notify();
    }
    fn search(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.query.read(cx).is_composing() {
            return;
        }
        match self
            .library()
            .and_then(|lib| lib.search(&Self::value(&self.query, cx)))
        {
            Ok(items) => {
                self.status = format!("{} local versions", items.len());
                self.packages = items
            }
            Err(e) => self.status = e.to_string(),
        }
        cx.notify()
    }
    fn pin_preview(&mut self, export: bool, cx: &mut Context<Self>) {
        if self.busy
            || [&self.pin_file, &self.name, &self.role]
                .iter()
                .any(|f| f.read(cx).is_composing())
        {
            return;
        }
        let path = Self::value(&self.pin_file, cx);
        let root = self.root.clone();
        let selection = export.then(|| {
            (
                self.kind.clone(),
                Self::value(&self.name, cx),
                self.role_value(cx),
            )
        });
        self.pin_review = None;
        self.busy = true;
        self.status = "Checking managed selection…".into();
        cx.notify();
        let selected = selection.clone();
        let review_path = path.clone();
        let job = cx.background_executor().spawn(async move {
            let lib = Library::local(&root)?;
            let file = std::path::Path::new(&review_path);
            match selected {
                Some((kind, name, role)) => lib.preview_export(file, &kind, &name, role.as_deref()),
                None => lib.preview_import(file),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                if s.pin_file.read(cx).is_composing()
                    || Self::value(&s.pin_file, cx) != path
                    || selection.as_ref().is_some_and(|(kind, name, role)| {
                        s.name.read(cx).is_composing()
                            || s.role.read(cx).is_composing()
                            || *kind != s.kind
                            || *name != Self::value(&s.name, cx)
                            || *role != s.role_value(cx)
                    })
                {
                    s.status = "Selection changed. Preview again.".into();
                } else {
                    match result {
                        Ok(review) => {
                            s.status = review.description();
                            s.pin_review = Some((review, path, selection));
                        }
                        Err(error) => s.status = error.to_string(),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn pin_apply(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.pin_file.read(cx).is_composing() {
            return;
        }
        let Some((review, path, selection)) = self.pin_review.take() else {
            return;
        };
        if Self::value(&self.pin_file, cx) != path
            || selection.as_ref().is_some_and(|(kind, name, role)| {
                self.name.read(cx).is_composing()
                    || self.role.read(cx).is_composing()
                    || *kind != self.kind
                    || *name != Self::value(&self.name, cx)
                    || *role != self.role_value(cx)
            })
        {
            self.status = "Selection changed. Preview again.".into();
            cx.notify();
            return;
        }
        self.busy = true;
        let exported = selection.is_some();
        self.status = "Applying reviewed selection…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { Library::local(&root)?.apply_pin(&review) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(undo) => {
                        s.packages.clear();
                        s.remove_confirm = None;
                        let outcome = if let Some(undo) = undo {
                            s.pin_undo = Some(undo);
                            "Selection imported"
                        } else if exported {
                            "Selection file saved"
                        } else {
                            "Already selected"
                        };
                        s.status = super::locale::tr(outcome).into();
                    }
                    Err(error) => s.status = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn pin_restore(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(undo) = self.pin_undo.clone() else {
            return;
        };
        self.busy = true;
        self.pin_review = None;
        self.status = "Restoring previous selection…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx
            .background_executor()
            .spawn(async move { Library::local(&root)?.undo_pin(&undo) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.status = match result {
                    Ok(()) => {
                        s.packages.clear();
                        s.remove_confirm = None;
                        s.pin_undo = None;
                        "Previous managed selection restored.".into()
                    }
                    Err(error) => error.to_string(),
                };
                cx.notify();
            });
        })
        .detach();
    }
}
impl gpui::EventEmitter<AttachPackage> for Inventory {}
impl Render for Inventory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div()
            .id("inventory-library")
            .size_full()
            .overflow_y_scroll()
            .p_5()
            .flex()
            .flex_col()
            .gap_3()
            .text_sm()
            .child(
                div()
                    .text_lg()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Harness library")),
            )
            .child(div().text_color(rgb(MUTED)).child(super::locale::tr(
                "Reviewed text · external harness settings unchanged",
            )))
            .child(self.status.clone())
            .child(
                button("Load installed declarations")
                    .on_click(cx.listener(|s, _, _, cx| s.load(cx))),
            );
        for entry in &self.rows {
            page = page.child(format!(
                "{:?} · {} · {} · {}{}",
                entry.kind,
                entry.name,
                entry.source,
                entry.version.as_deref().unwrap_or("version unknown"),
                if entry.conflict { " · duplicate" } else { "" }
            ));
        }
        page = page
            .child(
                button(if self.kind == Kind::Skill {
                    "Type · Skill"
                } else {
                    "Type · Agent"
                })
                .on_click(cx.listener(|s, _, _, cx| {
                    s.kind = if s.kind == Kind::Skill {
                        Kind::Agent
                    } else {
                        Kind::Skill
                    };
                    s.remove_confirm = None;
                    cx.notify()
                })),
            )
            .child(super::locale::tr("Name"))
            .child(div().h(px(30.)).child(self.name.clone()))
            .child(super::locale::tr("Version"))
            .child(div().h(px(30.)).child(self.version.clone()))
            .child(super::locale::tr("Role scope, blank for project"))
            .child(div().h(px(30.)).child(self.role.clone()))
            .child(super::locale::tr("Provenance label"))
            .child(div().h(px(30.)).child(self.source.clone()))
            .child(super::locale::tr("Local file or GitHub Markdown permalink"))
            .child(div().h(px(30.)).child(self.file.clone()))
            .child(super::locale::tr(
                "GitHub · use /blob/<commit SHA>/file.md · URL becomes provenance",
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("Preview file").on_click(cx.listener(|s, _, _, cx| s.preview(cx))),
                    )
                    .child(
                        button("Preview GitHub")
                            .on_click(cx.listener(|s, _, _, cx| s.preview_github(cx))),
                    )
                    .child(
                        button("Install reviewed version")
                            .on_click(cx.listener(|s, _, _, cx| s.manage(0, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("Select version / rollback")
                            .on_click(cx.listener(|s, _, _, cx| s.manage(1, cx))),
                    )
                    .child(
                        button(if self.remove_confirm.is_some() {
                            "Confirm deactivate"
                        } else {
                            "Remove active selection"
                        })
                        .on_click(cx.listener(|s, _, _, cx| s.manage(2, cx))),
                    ),
            );
        if let Some(preview) = &self.reviewed {
            let text = match preview {
                Preview::Local(_, text) => text.as_str(),
                Preview::GitHub(review) => {
                    let pkg = review.package();
                    page = page.child(format!(
                        "{:?} · {} · {} · {}\n{}",
                        pkg.kind,
                        pkg.name,
                        pkg.version,
                        pkg.role.as_deref().unwrap_or("Project"),
                        pkg.source
                    ));
                    review.text()
                }
            };
            page = page.child(
                div()
                    .id("inventory-preview")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .child(text.to_owned()),
            );
        }
        page = page
            .child(
                div()
                    .mt_4()
                    .text_color(rgb(MINT))
                    .child(super::locale::tr("Managed selection file")),
            )
            .child(super::locale::tr(
                "Absolute path for a project-scoped selection file",
            ))
            .child(div().h(px(30.)).child(self.pin_file.clone()))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button("Preview selection export")
                            .on_click(cx.listener(|s, _, _, cx| s.pin_preview(true, cx))),
                    )
                    .child(
                        button("Preview selection import")
                            .on_click(cx.listener(|s, _, _, cx| s.pin_preview(false, cx))),
                    ),
            )
            .when_some(self.pin_review.as_ref(), |page, (review, _, _)| {
                page.child(div().child(review.description())).child(
                    button("Confirm selection file")
                        .on_click(cx.listener(|s, _, _, cx| s.pin_apply(cx))),
                )
            })
            .when_some(self.pin_undo.as_ref(), |page, undo| {
                page.child(div().child(undo.description())).child(
                    button("Undo last selection import")
                        .on_click(cx.listener(|s, _, _, cx| s.pin_restore(cx))),
                )
            });
        page = page
            .child(super::locale::tr("Search local packages"))
            .child(div().h(px(30.)).child(self.query.clone()))
            .child(button("Search library").on_click(cx.listener(|s, _, _, cx| s.search(cx))));
        for item in &self.packages {
            let label = format!(
                "{:?} · {} · {} · {} · {}{}",
                item.kind,
                item.name,
                item.version,
                item.role.as_deref().unwrap_or("project"),
                item.source,
                if item.current { " · selected" } else { "" }
            );
            let package = item.clone();
            let row = div().flex().gap_2().child(label).when(item.current, |row| {
                row.child(button("Attach to selected role").on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(AttachPackage(package.clone()))),
                ))
            });
            page = page.child(row);
        }
        page
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Inventory {
    #[cfg(unix)]
    pub(super) fn fixture_github(&mut self, step: u8, cx: &mut Context<Self>) {
        let url = "https://github.com/fixture/library/blob/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/demo/SKILL.md";
        if step == 0 {
            for (field, value) in [
                (&self.name, "example"),
                (&self.version, "1"),
                (&self.role, "Tester"),
                (&self.file, url),
            ] {
                field.update(cx, |f, cx| f.set(value.into(), cx));
            }
            self.preview_github(cx);
            return;
        }
        let Some(Preview::GitHub(review)) = &self.reviewed else {
            panic!("{}", self.status)
        };
        assert_eq!(review.text(), "검토한 외부 문서\n");
        let lib = self.library().unwrap();
        self.role.update(cx, |f, cx| f.set("Other".into(), cx));
        self.manage(0, cx);
        assert!(lib.search("").unwrap().is_empty());
        self.role.update(cx, |f, cx| f.set("Tester".into(), cx));
        self.manage(0, cx);
        assert_eq!(
            lib.reviewed_text(&Kind::Skill, "example", Some("Tester"))
                .unwrap(),
            "검토한 외부 문서\n"
        );
        assert_eq!(lib.search("").unwrap()[0].source, url);
        assert!(self.reviewed.is_none());
    }
    pub(super) fn fixture_pin(&mut self, step: u8, cx: &mut Context<Self>) {
        let file = self.root.join("review.json");
        let lib = self.library().unwrap();
        let active = || lib.reviewed_text(&Kind::Skill, "demo", None).unwrap();
        match step {
            0 => {
                for version in ["1", "2"] {
                    let source = self.root.join("fixture.md");
                    fs::write(&source, version).unwrap();
                    lib.install(
                        &Package {
                            kind: Kind::Skill,
                            name: "demo".into(),
                            role: None,
                            source: "fixture".into(),
                            version: version.into(),
                            current: false,
                        },
                        &source,
                        version,
                    )
                    .unwrap();
                }
                self.name.update(cx, |f, cx| f.set("demo".into(), cx));
                self.pin_file
                    .update(cx, |f, cx| f.set(file.display().to_string(), cx));
                self.pin_preview(true, cx);
            }
            1 => {
                use kitweft_core::policy::{Action, Rules};
                assert!(self.pin_review.is_some(), "{}", self.status);
                let blocked = Rules::load(&self.root)
                    .unwrap()
                    .toggle(Action::Transfer)
                    .unwrap();
                let review = &self.pin_review.as_ref().unwrap().0;
                assert_eq!(
                    lib.apply_pin(review).err().unwrap().kind(),
                    std::io::ErrorKind::PermissionDenied
                );
                assert!(!file.exists());
                blocked.toggle(Action::Transfer).unwrap();
                self.name.update(cx, |f, cx| f.set("different".into(), cx));
                self.pin_apply(cx);
                assert!(!self.busy && !file.exists());
                self.name.update(cx, |f, cx| f.set("demo".into(), cx));
                self.pin_preview(true, cx);
            }
            2 | 4 => self.pin_apply(cx),
            3 => {
                assert!(file.is_file(), "{}", self.status);
                lib.select(&Kind::Skill, "demo", None, "1").unwrap();
                self.pin_preview(false, cx);
            }
            5 => {
                assert_eq!(active(), "2", "{}", self.status);
                assert!(self.pin_undo.is_some());
                self.pin_restore(cx);
            }
            6 => {
                assert_eq!(active(), "1", "{}", self.status);
                assert!(self.pin_undo.is_none());
            }
            _ => unreachable!(),
        }
    }
}
