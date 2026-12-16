use super::*;
use kitweft_core::catalog::{self, Project};
use serde_json::Value;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Filter {
    Active,
    Starred,
    Archived,
    Recent,
}
pub struct Projects {
    root: PathBuf,
    items: Vec<Project>,
    child_counts: std::sync::Arc<std::collections::BTreeMap<PathBuf, usize>>,
    missing: std::collections::BTreeSet<PathBuf>,
    moved: std::collections::BTreeMap<PathBuf, catalog::locations::Candidate>,
    meta: Value,
    groups: std::collections::BTreeMap<String, String>,
    settings: Option<PathBuf>,
    selected: Option<(PathBuf, &'static str)>,
    field: Entity<TextInput>,
    query: Entity<TextInput>,
    filter: Filter,
    status: String,
    scanning: bool,
    creating: bool,
}

fn key(path: &Path) -> &str {
    path.to_str().unwrap_or("")
}
fn age(now: u64, stamp: u64) -> String {
    let Some(seconds) = now.checked_sub(stamp) else {
        return locale::tr("Check clock").into();
    };
    match seconds {
        0..60 => locale::tr("Just now").into(),
        60..3600 => format!("{}{}", seconds / 60, locale::tr("m ago")),
        3600..86400 => format!("{}{}", seconds / 3600, locale::tr("h ago")),
        _ => format!("{}{}", seconds / 86400, locale::tr("d ago")),
    }
}
fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn matches(item: &Project, entry: &Value, filter: Filter, terms: &[&str]) -> bool {
    if (entry["archived"] == true) != (filter == Filter::Archived)
        || (filter == Filter::Starred && entry["favorite"] != true)
        || (filter == Filter::Recent && !entry["opened"].is_u64())
    {
        return false;
    }
    if terms.is_empty() {
        return true;
    }
    let fields = [
        ("path", item.path.to_string_lossy().to_lowercase()),
        ("stack", item.stack.to_lowercase()),
        ("group", item.group.to_lowercase()),
        (
            "parent",
            entry["parent"].as_str().unwrap_or_default().to_lowercase(),
        ),
        (
            "tag",
            entry["tags"].as_str().unwrap_or_default().to_lowercase(),
        ),
        (
            "note",
            entry["note"].as_str().unwrap_or_default().to_lowercase(),
        ),
    ];
    terms.iter().all(|&term| {
        if let Some((key, value)) = term.split_once(':')
            && let Some((_, text)) = fields.iter().find(|(name, _)| *name == key)
        {
            if value.is_empty() {
                return true;
            }
            return match key {
                "stack" => text
                    .split(" · ")
                    .any(|s| s == value || s.replace(' ', "-") == value),
                "tag" => text
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .any(|tag| tag == value),
                _ => text.contains(value),
            };
        }
        fields.iter().any(|(_, text)| text.contains(term))
    })
}

impl Projects {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| TextInput::new(cx, "Search projects"));
        cx.observe(&query, |_, _, cx| cx.notify()).detach();
        Self {
            root: PathBuf::new(),
            items: vec![],
            child_counts: Default::default(),
            missing: Default::default(),
            moved: Default::default(),
            meta: Value::Null,
            groups: Default::default(),
            settings: std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(".kitweft")),
            selected: None,
            field: cx.new(|cx| TextInput::new(cx, "Project setting")),
            query,
            filter: Filter::Active,
            status: String::new(),
            scanning: false,
            creating: false,
        }
    }
    pub fn editing(&self) -> bool {
        self.creating || self.selected.is_some()
    }
    pub fn refresh_if_idle(&mut self, cx: &mut Context<Self>) {
        if !self.root.as_os_str().is_empty() && !self.query.read(cx).is_composing() {
            self.scan(self.root.clone(), cx);
        }
    }
    pub fn scan(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if self.scanning || self.selected.is_some() {
            return;
        }

        self.selected = None;
        self.scanning = true;
        self.status = "Scanning folders…".into();
        cx.notify();
        let settings = self.settings.clone();
        let job = cx.background_executor().spawn(async move {
            let root = root.canonicalize()?;
            let mut index = catalog::scan(&root)?;
            let (groups, meta, warning) = if let Some(ref dir) = settings {
                let groups = catalog::load_groups(&dir.join("groups.json"));
                let meta_file = dir.join("projects.json");
                let remembered = catalog::details(&meta_file).and_then(|current| {
                    if index
                        .items
                        .iter()
                        .all(|item| current.get(key(&item.path)).is_some())
                    {
                        Ok(())
                    } else {
                        catalog::remember_discovered(&meta_file, &index.items)
                    }
                });
                let meta = remembered.and_then(|()| catalog::details(&meta_file));
                let warning = if groups.is_err() || meta.is_err() {
                    " · settings unreadable; check Backups"
                } else {
                    ""
                };
                (
                    groups.unwrap_or_default(),
                    meta.unwrap_or_default(),
                    warning,
                )
            } else {
                (Default::default(), Value::Null, "")
            };
            catalog::apply_inclusions(&mut index, &root, &meta);
            catalog::apply_groups(&mut index.items, &groups);
            let mut warning = warning.to_owned();
            let child_counts = match settings
                .as_ref()
                .map(|dir| catalog::relations::counts(dir, &root, &index.items, &meta))
            {
                Some(Ok(counts)) => counts,
                other => {
                    if other.is_some() {
                        warning.push_str(" · relation index unavailable, using saved metadata");
                    }
                    catalog::relations::direct_counts(&root, &index.items, &meta)
                }
            };
            let missing = groups
                .keys()
                .chain(meta.as_object().into_iter().flat_map(|m| m.keys()))
                .map(PathBuf::from)
                .filter(|path| path.starts_with(&root) && matches!(path.try_exists(), Ok(false)))
                .collect();
            let mut moved = if let Some(dir) = settings
                .as_ref()
                .filter(|_| meta.is_object() && !index.limited && index.skipped == 0)
            {
                catalog::locations::detect(dir, &root, &index.items, &missing).unwrap_or_else(
                    |_| {
                        warning.push_str(" · location hints unavailable");
                        Default::default()
                    },
                )
            } else {
                Default::default()
            };
            moved.retain(|old, hint| {
                catalog::check_relink(&meta, &groups, key(old), key(hint.path())).is_ok()
            });
            Ok::<_, std::io::Error>((
                index,
                meta,
                groups,
                warning,
                root,
                missing,
                child_counts,
                moved,
            ))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.scanning = false;
                s.selected = None;
                match result {
                    Err(e) => s.status = e.to_string(),
                    Ok((index, meta, groups, warning, root, missing, child_counts, moved)) => {
                        s.child_counts = std::sync::Arc::new(child_counts);
                        let delta = if s.root == root {
                            let before: std::collections::BTreeSet<_> =
                                s.items.iter().map(|p| &p.path).collect();
                            let after: std::collections::BTreeSet<_> =
                                index.items.iter().map(|p| &p.path).collect();
                            let added = after.difference(&before).count();
                            let removed = before.difference(&after).count();
                            if added + removed > 0 {
                                format!(" · {added} added · {removed} no longer listed")
                            } else {
                                String::new()
                            }
                        } else {
                            String::new()
                        };
                        s.missing = missing;
                        s.moved = moved;
                        s.root = root;
                        s.groups = groups;
                        s.meta = meta;
                        s.items = index.items;
                        s.status = format!(
                            "{} projects · {} unreadable{}{warning}{delta}",
                            s.items.len(),
                            index.skipped,
                            if index.limited {
                                " · scan limit reached"
                            } else {
                                ""
                            }
                        );
                    }
                }
                cx.notify()
            });
        })
        .detach();
    }

    fn choose(
        &mut self,
        path: PathBuf,
        field: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.scanning {
            return;
        }
        if self.selected.is_some() {
            self.status = "Save or cancel the current field first.".into();
            cx.notify();
            return;
        }
        let value = if field == "relink" {
            self.moved
                .get(&path)
                .and_then(|candidate| candidate.path().to_str())
                .unwrap_or_default()
                .to_owned()
        } else if field == "group" {
            self.groups.get(key(&path)).cloned().unwrap_or_default()
        } else {
            self.meta[key(&path)][field]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        self.selected = Some((path, field));
        self.field.update(cx, |input, cx| input.set(value, cx));
        w.focus(&self.field.focus_handle(cx), cx);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.scanning || self.field.read(cx).is_composing() {
            return;
        }
        let Some((path, field)) = self.selected.clone() else {
            return;
        };
        let value = self.field.read(cx).value().to_owned();
        if field == "new private Rust project" {
            self.creating = true;
            self.scanning = true;
            self.status = "Preparing a private Rust project…".into();
            let parent = self.root.clone();
            let job = cx
                .background_executor()
                .spawn(async move { kitweft_core::harness::new_private_rust(&parent, &value) });
            cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |s, cx| {
                    s.scanning = false;
                    s.creating = false;
                    match result {
                        Ok(folder) => {
                            s.selected = None;
                            s.status = "Private Rust project created".into();
                            cx.emit(OpenProject(folder));
                        }
                        Err(e) => s.status = e.to_string(),
                    }
                    cx.notify();
                });
            })
            .detach();
        } else if field == "parent" {
            let Some(dir) = &self.settings else { return };
            match catalog::set_parent(&dir.join("projects.json"), &self.root, &path, &value) {
                Ok(meta) => {
                    self.meta = meta;
                    self.child_counts = std::sync::Arc::new(catalog::relations::direct_counts(
                        &self.root,
                        &self.items,
                        &self.meta,
                    ));
                    self.selected = None;
                    self.status = "Project link saved".into();
                }
                Err(error) => self.status = error.to_string(),
            }
        } else if field == "include folder" {
            self.include(Path::new(value.trim()), true, cx);
        } else if field == "new folder" {
            match catalog::create_folder(&self.root, &value) {
                Ok(folder) => {
                    self.selected = None;
                    cx.emit(OpenProject(folder))
                }
                Err(e) => self.status = e.to_string(),
            }
        } else if field == "relink" {
            if let Some(dir) = &self.settings {
                let entered = self.root.join(&value);
                let replacement = if value.trim().is_empty() {
                    Err(std::io::Error::other("Enter a replacement folder"))
                } else {
                    entered.canonicalize()
                };
                match replacement.and_then(|replacement| {
                    if let Some(candidate) = self.moved.get(&path)
                        && (entered == candidate.path() || replacement == candidate.path())
                    {
                        candidate.validate()?;
                        if replacement != candidate.path() {
                            return Err(std::io::Error::other(
                                "Suggested project changed. Scan again.",
                            ));
                        }
                    }

                    if !replacement.starts_with(&self.root) {
                        return Err(std::io::Error::other(
                            "Choose a folder inside the scanned root",
                        ));
                    }
                    catalog::relink(
                        &dir.join("projects.json"),
                        &dir.join("groups.json"),
                        &path,
                        &replacement,
                    )
                }) {
                    Ok(()) => {
                        self.selected = None;
                        self.scan(self.root.clone(), cx);
                        return;
                    }
                    Err(e) => self.status = e.to_string(),
                }
            }
        } else if let Some(dir) = &self.settings
            && let Some(item) = self.items.iter_mut().find(|p| p.path == path)
        {
            if field == "group" {
                match catalog::set_group(&dir.join("groups.json"), &path, &value) {
                    Ok(group) => {
                        if value.trim().is_empty() {
                            self.groups.remove(key(&path));
                        } else {
                            self.groups.insert(key(&path).to_owned(), group.clone());
                        }
                        item.group = group;
                        self.selected = None;
                        self.status = "Group saved".into()
                    }
                    Err(e) => self.status = e.to_string(),
                }
            } else {
                self.edit(&path, field, &value, cx)
            }
        }
        cx.notify();
    }

    fn include(&mut self, path: &Path, enabled: bool, cx: &mut Context<Self>) {
        if !enabled && self.selected.is_some() {
            self.status = "Save or cancel the current field first.".into();
            cx.notify();
            return;
        }
        if self.scanning {
            return;
        }
        let Some(dir) = &self.settings else {
            self.status = "User settings unavailable".into();
            cx.notify();
            return;
        };
        match catalog::include_folder(&dir.join("projects.json"), &self.root, path, enabled) {
            Ok(()) => {
                self.selected = None;
                self.scan(self.root.clone(), cx);
            }
            Err(e) => {
                self.status = e.to_string();
                cx.notify();
            }
        }
    }

    fn edit(&mut self, path: &Path, field: &str, value: &str, cx: &mut Context<Self>) {
        if self.scanning {
            return;
        }
        let Some(dir) = &self.settings else {
            self.status = "User settings unavailable".into();
            cx.notify();
            return;
        };
        match catalog::edit(&dir.join("projects.json"), path, field, value) {
            Ok(meta) => {
                self.meta = meta;
                self.status = "Saved locally · source unchanged".into();
                if self
                    .selected
                    .as_ref()
                    .is_some_and(|(p, f)| p == path && *f == field)
                {
                    self.selected = None
                }
            }
            Err(e) => self.status = e.to_string(),
        }
        cx.notify();
    }

    fn measure(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let title = label(&path);
        let entry = self.meta[key(&path)].clone();
        let logs = catalog::retention(&entry, "log_days");
        let cache = catalog::retention(&entry, "cache_days");
        self.status = format!("Measuring {title}…");
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async move { catalog::space(&path, &entry) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.status = match result {
                    Ok(v) => format!(
                        "{title} · {} {} · {:.2} MiB files · {:.2} MiB cache · {} skipped · Review only after stopping services: {} B logs ≥ {logs}d, {} B cache ≥ {cache}d",
                        locale::tr("Last file change"),
                        v.newest_file.and_then(|t|t.duration_since(std::time::UNIX_EPOCH).ok()).map_or_else(||"—".into(),|t|age(now_seconds(),t.as_secs())),
                        v.files as f64 / 1048576.,
                        v.cache as f64 / 1048576.,
                        v.skipped,v.old_logs,v.old_cache
                    ),
                    Err(e) => e.to_string(),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

pub struct OpenProject(pub PathBuf);
impl EventEmitter<OpenProject> for Projects {}
impl Render for Projects {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.query.read(cx).value().to_lowercase();
        let terms = query.split_whitespace().collect::<Vec<_>>();
        let mut indices = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| matches(item, &self.meta[key(&item.path)], self.filter, &terms))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        indices.sort_by_key(|&i| {
            let item = &self.items[i];
            let data = &self.meta[key(&item.path)];
            (
                std::cmp::Reverse(if self.filter == Filter::Recent {
                    data["opened"].as_u64().unwrap_or_default()
                } else {
                    0
                }),
                data["favorite"] != true,
                item.group.clone(),
            )
        });
        let count = indices.len();
        let now = now_seconds();
        let child_counts = self.child_counts.clone();
        let list = uniform_list(
            "projects",
            count,
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|i| {
                        indices
                            .get(i)
                            .and_then(|index| s.items.get(*index))
                            .map(|item| {
                                let path = item.path.clone();
                                let data = &s.meta[key(&path)];
                                let star = path.clone();
                                let archive = path.clone();
                                let space = path.clone();
                                let mut actions =
                                    div()
                                        .flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            button(if data["favorite"] == true {
                                                "★"
                                            } else {
                                                "☆"
                                            })
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                s.edit(&star, "favorite", "", cx)
                                            })),
                                        )
                                        .child(
                                            button(if data["archived"] == true {
                                                "Restore"
                                            } else {
                                                "Archive"
                                            })
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                s.edit(&archive, "archived", "", cx)
                                            })),
                                        )
                                        .child(button("Size").on_click(cx.listener(
                                            move |s, _, _, cx| s.measure(space.clone(), cx),
                                        )));
                                if data["included"] == true {
                                    let p = path.clone();
                                    actions = actions.child(button("Remove exception").on_click(
                                        cx.listener(move |s, _, _, cx| s.include(&p, false, cx)),
                                    ));
                                }
                                for (field, name) in [
                                    ("group", "Group"),
                                    ("parent", "Parent"),
                                    ("tags", "Tags"),
                                    ("note", "Note"),
                                    ("icon", "Icon"),
                                    ("link", "Link"),
                                    ("log_days", "Log days"),
                                    ("cache_days", "Cache days"),
                                ] {
                                    let p = path.clone();
                                    actions = actions.child(button(name).on_click(cx.listener(
                                        move |s, _, w, cx| s.choose(p.clone(), field, w, cx),
                                    )));
                                }
                                let group = if item.group == key(&path) {
                                    label(&path)
                                } else {
                                    item.group.clone()
                                };
                                let group = if let Some(parent) = data["parent"].as_str() {
                                    format!("{} / {group}", label(Path::new(parent)))
                                } else {
                                    group
                                };
                                let group = format!(
                                    "{group} · {} children",
                                    child_counts.get(&path).copied().unwrap_or(0)
                                );
                                div()
                                    .id(("project", i))
                                    .h(px(126.))
                                    .border_b_1()
                                    .border_color(rgb(EDGE))
                                    .py_2()
                                    .child(div().text_color(rgb(MINT)).truncate().child(format!(
                                        "{} {}    ·    {}    ·    {}",
                                        data["icon"].as_str().unwrap_or(""),
                                        group,
                                        item.stack,
                                        data["tags"].as_str().unwrap_or("")
                                    )))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .truncate()
                                            .child(path.display().to_string()),
                                    )
                                    .child(div().h(px(26.)).truncate().child(format!(
                                            "{}{}   {}",
                                            data["opened"]
                                                .as_u64()
                                                .map(|stamp| format!(
                                                    "{} {}  ·  ",
                                                    locale::tr("Last opened"),
                                                    age(now, stamp)
                                                ))
                                                .unwrap_or_default(),
                                            data["note"].as_str().unwrap_or(""),
                                            data["link"].as_str().unwrap_or("")
                                        )))
                                    .child(actions.child(button("Open").on_click(cx.listener(
                                        move |s, _, _, cx| {
                                            if s.scanning || s.selected.is_some() {
                                                return;
                                            }
                                            s.edit(&path, "opened", "", cx);
                                            cx.emit(OpenProject(path.clone()))
                                        },
                                    ))))
                            })
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1();
        let mut row = div()
            .id("filters")
            .overflow_x_scroll()
            .flex()
            .items_center()
            .gap_2()
            .child(super::locale::tr("Find"))
            .child(
                div()
                    .w(px(205.))
                    .h(px(28.))
                    .bg(rgb(0x17232b))
                    .child(self.query.clone()),
            );
        for (label, kind) in [
            ("Active", Filter::Active),
            ("Starred", Filter::Starred),
            ("Recent", Filter::Recent),
            ("Archived", Filter::Archived),
        ] {
            row = row.child(
                button(label)
                    .when(self.filter == kind, |b| b.text_color(rgb(MINT)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.filter = kind;
                        cx.notify()
                    })),
            );
        }
        row = row
            .child(
                button("Refresh").on_click(cx.listener(|s, _, _, cx| s.scan(s.root.clone(), cx))),
            )
            .child(button("Include folder").on_click(
                cx.listener(|s, _, w, cx| s.choose(s.root.clone(), "include folder", w, cx)),
            ))
            .child(
                button("New private Rust project").on_click(cx.listener(|s, _, w, cx| {
                    s.choose(s.root.clone(), "new private Rust project", w, cx)
                })),
            )
            .child(button("New folder").on_click(
                cx.listener(|s, _, w, cx| s.choose(s.root.clone(), "new folder", w, cx)),
            ));
        div()
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .text_sm()
            .child(row)
            .child(div().text_xs().text_color(rgb(MUTED)).child(super::locale::tr("stack:rust   tag:backend   group:team   path:api   note:review   parent:app")))
            .child(format!("{count} visible · {}", self.status))
            .child(list)
            .children(self.missing.iter().map(|path| {
                let selected = path.clone();
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0()
                        .child(div().child(format!("Missing · {}", path.display())))
                        .when_some(self.moved.get(path),|d,candidate|d.child(div().text_color(rgb(MINT)).child(format!("{} · {}",locale::tr("Possible move"),candidate.path().display())))))
                    .child(button("Reconnect").on_click(
                        cx.listener(move |s, _, w, cx| s.choose(selected.clone(), "relink", w, cx)),
                    ))
            }))
            .when_some(self.selected.as_ref(), |d, (path, field)| {
                let hint = if *field=="relink"{
                    locale::tr(" · Check the folder before saving. Project metadata only. Permissions stay separate.")
                } else if *field == "new private Rust project" {
                    " · Creates Cargo.toml, src/main.rs, .gitignore and local harness instructions"
                } else if *field == "parent" {
                    " · Enter a project path or clear to unlink"
                } else {
                    ""
                };
                d.child(format!("{} · {field}{hint}", label(path))).child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .bg(rgb(0x17232b))
                                .h(px(44.))
                                .child(self.field.clone()),
                        )
                        .child(button("Save").on_click(cx.listener(|s, _, _, cx| s.save(cx))))
                        .child(button("Cancel").on_click(cx.listener(|s, _, _, cx| {
                            if !s.creating {
                                s.selected = None;
                            }
                            cx.notify()
                        }))),
                )
            })
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Projects {
    pub(super) fn fixture_move(
        &mut self,
        step: u8,
        root: &Path,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.scanning {
            return true;
        }
        let old = root.join("orbit");
        let new = root.join("이동");
        let settings = self.settings.as_ref().unwrap().clone();
        match step {
            0 => {
                std::fs::create_dir(&old).unwrap();
                std::fs::write(old.join("Cargo.toml"), "[package]\nname='orbit'\n").unwrap();
                self.scan(root.into(), cx);
            }
            1 => {
                assert!(self.items.iter().any(|p| p.path == old), "{}", self.status);
                catalog::edit(&settings.join("projects.json"), &old, "note", "keep note").unwrap();
                catalog::set_group(&settings.join("groups.json"), &old, "orbital").unwrap();
                std::fs::rename(&old, &new).unwrap();
                self.scan(root.into(), cx);
            }
            2 => {
                assert_eq!(self.moved.get(&old).unwrap().path(), new);
                assert_eq!(self.meta[key(&old)]["note"], "keep note");
                self.choose(old.clone(), "relink", w, cx);
                assert_eq!(self.field.read(cx).value(), key(&new));
                std::fs::rename(&new, root.join("parked")).unwrap();
                std::fs::create_dir(&new).unwrap();
                self.save(cx);
                assert!(self.selected.is_some() && !self.scanning);
                std::fs::remove_dir(&new).unwrap();
                std::fs::rename(root.join("parked"), &new).unwrap();
                self.save(cx);
                assert!(self.scanning, "{}", self.status);
            }
            _ => {
                assert_eq!(self.meta[key(&new)]["note"], "keep note");
                assert_eq!(self.groups[key(&new)], "orbital");
                assert!(!self.missing.contains(&old));
                assert!(new.join("Cargo.toml").is_file());
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn activity_age_handles_unit_boundaries_and_clock_drift() {
        use super::{age, locale};
        assert_eq!(age(100, 101), locale::tr("Check clock"));
        assert_eq!(age(100, 41), locale::tr("Just now"));
        for (seconds, label) in [(60, "m ago"), (3600, "h ago"), (86400, "d ago")] {
            assert_eq!(age(seconds, 0), format!("1{}", locale::tr(label)));
        }
    }
    #[test]
    fn filters_combine_and_archive_is_separate() {
        use super::{Filter, Project};
        let matches = |item: &Project, meta: &serde_json::Value, filter, query: &str| {
            super::matches(
                item,
                meta,
                filter,
                &query.to_lowercase().split_whitespace().collect::<Vec<_>>(),
            )
        };
        let item = Project {
            path: "demo".into(),
            group: "Club".into(),
            stack: "Rust · React Native".into(),
        };
        let mut meta = serde_json::json!({"tags":"backend","favorite":true});
        assert!(matches(&item, &meta, Filter::Starred, "rust BACKEND club"));
        assert!(matches(
            &item,
            &meta,
            Filter::Starred,
            "STACK:rust stack:react-native tag:backend group:club path:demo"
        ));
        assert!(!matches(&item, &meta, Filter::Active, "tag:back"));
        assert!(matches(&item, &meta, Filter::Active, "stack:rust tag:"));
        assert!(!matches(&item, &meta, Filter::Active, "stack:go tag:"));
        assert!(!matches(&item, &meta, Filter::Active, "stack:backend"));
        meta["note"] = "Python 자료".into();
        assert!(matches(&item, &meta, Filter::Active, "note:자료 python"));
        assert!(!matches(&item, &meta, Filter::Active, "stack:python"));
        assert!(!matches(&item, &meta, Filter::Recent, ""));
        meta["archived"] = true.into();
        assert!(!matches(&item, &meta, Filter::Active, ""));
        assert!(matches(&item, &meta, Filter::Archived, "demo"));
    }
}
