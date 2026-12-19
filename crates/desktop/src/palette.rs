use super::*;
actions!(
    kitweft,
    [
        Commands,
        ChooseTool,
        DismissTools,
        NextResult,
        PreviousResult
    ]
);

fn matches(query: &str, name: &str, translated: &str) -> bool {
    let terms = format!("{name} {translated}").to_lowercase();
    query
        .split_whitespace()
        .all(|word| terms.contains(&word.to_lowercase()))
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Destination {
    Tool(Pane, &'static str),
    Project(PathBuf),
    File(EntityId, PathBuf, bool),
    Session(EntityId, u32, &'static str, &'static str),
    Role(EntityId, u64, usize, String, &'static str),
    Services,
    Search,
}

impl Destination {
    fn same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Session(a, ..), Self::Session(b, ..)) => a == b,
            (Self::File(a, p, _), Self::File(b, q, _)) => a == b && p == q,
            (Self::Role(a, g, i, ..), Self::Role(b, h, j, ..)) => (a, g, i) == (b, h, j),
            _ => self == other,
        }
    }
    fn title(&self) -> String {
        match self {
            Self::File(_, path, _) => path.display().to_string(),
            Self::Session(_, pid, kind, _) => format!("{} · PID {pid}", locale::tr(kind)),
            Self::Role(_, _, index, name, _) => format!("#{} · {name}", index + 1),
            Self::Tool(_, key) => locale::tr(key).into(),
            Self::Search => locale::tr("Search project").into(),
            Self::Services => locale::tr("Services").into(),
            Self::Project(path) => format!("@ {}", path.display()),
        }
    }
    fn category(&self) -> &'static str {
        match self {
            Self::File(..) => "Open file",
            Self::Session(_, _, kind, _) => kind,
            Self::Role(..) => "Mission role",
            Self::Project(_) => "Projects",
            _ => "Commands",
        }
    }
    fn status(&self) -> &'static str {
        match self {
            Self::File(_, _, true) => "Unsaved",
            Self::Session(_, _, _, state) | Self::Role(_, _, _, _, state) => state,
            _ => "",
        }
    }
    fn includes(&self, query: &str) -> bool {
        let terms = format!(
            "{} {} {} {} {}",
            self.title(),
            self.category(),
            locale::tr(self.category()),
            self.status(),
            locale::tr(self.status())
        );
        matches(query, &terms, "")
    }
}

fn purpose(pane: Pane) -> (&'static str, &'static str) {
    match pane {
        Pane::Extensions => (
            "Connect MCP servers or compare PNGs",
            "Craft Anything Figma Docker Unity Blender Godot REA plugin",
        ),
        Pane::Usage => ("Check tokens, costs and budget limits", "quota spending"),
        Pane::Providers => (
            "Choose an AI and review a message",
            "Gemini Claude Antigravity agy Ollama Aider OpenCode chat",
        ),
        Pane::Control => ("Assign roles and review blocked tasks", "team parallel"),
        Pane::Recovery => (
            "Resume work and reopen saved conversations",
            "Codex restore sessions",
        ),
        Pane::Permissions => ("Manage project access and data sharing", "security privacy"),
        Pane::Monitor => ("Find running services and ports", "PID localhost"),
        Pane::Backups => ("Save or restore settings and history", "WebDAV sync"),
        Pane::Remote => (
            "Review pull requests, issues and CI",
            "pull request PR issue clone",
        ),
        Pane::Projects => ("Find favorites or create a project", "favorite archive"),
        Pane::Source => ("Review changes and stage files", "Git diff stage commit"),
        _ => ("", ""),
    }
}

fn choices(query: &str, recent: &[PathBuf]) -> Vec<Destination> {
    let mut results = Vec::new();
    let projects = query.trim_start().strip_prefix('@');
    if projects.is_none() {
        let mut related = Vec::new();
        for &(pane, name) in TOOLS {
            if query.is_empty() || matches(query, name, locale::tr(name)) {
                results.push(Destination::Tool(pane, name));
                continue;
            }
            let (hint, keywords) = purpose(pane);
            if !hint.is_empty()
                && matches(
                    query,
                    &format!("{name} {hint} {keywords}"),
                    &format!("{} {}", locale::tr(name), locale::tr(hint)),
                )
            {
                related.push(Destination::Tool(pane, name));
            }
        }
        if matches(query, "Search project", locale::tr("Search project")) {
            results.push(Destination::Search);
        }
        if matches(query, "Services", locale::tr("Services")) {
            results.push(Destination::Services);
        }
        results.extend(related);
    }
    results.extend(
        recent
            .iter()
            .filter(|path| matches(projects.unwrap_or(query), &path.to_string_lossy(), ""))
            .cloned()
            .map(Destination::Project),
    );
    results
}

fn selected(items: &[Destination], selection: Option<&Destination>) -> Option<usize> {
    match selection {
        Some(value) => items.iter().position(|v| v.same_target(value)),
        None => (!items.is_empty()).then_some(0),
    }
}

impl Workspace {
    pub(super) fn toggle_palette(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let field = self.commands.focus_handle(cx);
        if self.palette_open && field.is_focused(w) {
            self.close_palette(w, cx);
            return;
        }
        self.previous_focus = w.focused(cx).map(|focus| focus.downgrade());
        if self.palette_open {
            w.focus(&field, cx);
            return;
        }
        self.palette_open = true;
        self.palette_scroll.scroll_to_item(0);
        self.palette_selection = None;
        self.commands
            .update(cx, |field, cx| field.set(String::new(), cx));
        w.focus(&self.commands.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn close_palette(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.commands.read(cx).is_composing() {
            return;
        }
        self.palette_open = false;
        let previous = self
            .previous_focus
            .take()
            .and_then(|handle| handle.upgrade());
        w.focus(previous.as_ref().unwrap_or(&self.focus), cx);
        cx.notify();
    }

    fn active_work(&self, cx: &App) -> Vec<Destination> {
        let mut open = Vec::new();
        for tab in &self.shells {
            let shell = tab.read(cx);
            let kind = if shell.remote.is_some() {
                "SSH terminal"
            } else if shell.command.is_some() {
                "Services"
            } else {
                "Terminal"
            };
            let state = if shell.failed_service() {
                "Failed"
            } else if shell.running() {
                "Running"
            } else {
                "Exited"
            };
            open.push(Destination::Session(
                tab.entity_id(),
                shell.pid,
                kind,
                state,
            ));
        }
        for (index, name, state) in self.mission.read(cx).role_targets() {
            open.push(Destination::Role(
                self.mission.entity_id(),
                self.mission.read(cx).generation,
                index,
                name,
                state,
            ));
        }
        open.sort_by_key(|target| match target.status() {
            "Awaiting approval" => 0,
            "Failed" | "Blocked" => 1,
            "Running" => 2,
            "Ready" => 3,
            _ => 4,
        });
        open
    }

    pub(super) fn work_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.active_work(cx);
        let mut panel = div()
            .id("open-work-sidebar")
            .flex_none()
            .border_b_1()
            .border_color(rgb(EDGE))
            .pb_2()
            .mb_2();
        let expanded = !self.work_collapsed;
        panel = panel.child(
            div()
                .px_3()
                .mb_1()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    button("Open work")
                        .flex()
                        .gap_1()
                        .items_center()
                        .child(format!(
                            "{} {}",
                            rows.len(),
                            if expanded { "▾" } else { "▸" }
                        ))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.work_collapsed = !s.work_collapsed;
                            cx.notify();
                        })),
                )
                .child(
                    button("Find")
                        .id("find-open-work")
                        .aria_label(locale::tr("Find open work"))
                        .on_click(cx.listener(|s, _, w, cx| {
                            if !s.palette_open {
                                s.toggle_palette(w, cx);
                            }
                            if !s.commands.read(cx).is_composing() {
                                s.commands.update(cx, |input, cx| input.set("#".into(), cx));
                                s.palette_selection = None;
                                w.focus(&s.commands.focus_handle(cx), cx);
                            }
                        })),
                ),
        );
        if !expanded {
            return panel;
        }
        let mut list = div().id("active-tasks").max_h(px(174.)).overflow_y_scroll();
        for (i, target) in rows.into_iter().enumerate() {
            let status = target.status();
            let name = target.title();
            let color = match status {
                "Awaiting approval" | "Blocked" => 0xffbc87,
                "Failed" => 0xff9d91,
                "Running" => MINT,
                _ => MUTED,
            };
            let selected = matches!(target,Destination::Session(id,..) if self.active_shell.and_then(|i|self.shells.get(i)).is_some_and(|tab|tab.entity_id()==id));
            list = list.child(
                div()
                    .id(("active-work", i))
                    .role(Role::Button)
                    .aria_label(format!("{name} · {}", locale::tr(status)))
                    .tab_index(0)
                    .focus_visible(keyboard_focus)
                    .mx_2()
                    .px_2()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(rgb(0x204438)))
                    .hover(|d| d.bg(rgb(0x283440)))
                    .child(div().flex_none().size(px(6.)).rounded_full().bg(rgb(color)))
                    .child(div().flex_1().min_w_0().truncate().text_sm().child(name))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(color))
                            .child(locale::tr(status)),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !s.palette_open
                            && s.active_work(cx).iter().any(|t| t.same_target(&target))
                        {
                            s.activate_destination(target.clone(), w, cx);
                        }
                    })),
            );
        }
        panel.child(list)
    }
    fn choices(&self, cx: &App) -> Vec<Destination> {
        let query = self.commands.read(cx).value().trim();
        let recent = self.recent.as_deref().unwrap_or_default();
        if query.starts_with('@') {
            return choices(query, recent);
        }
        let filter = query.strip_prefix('#');
        let terms = filter.unwrap_or(query);
        let mut open = Vec::new();
        let mut file = |path: &Path, input: &Entity<TextInput>, dirty: bool| {
            open.push(Destination::File(
                input.entity_id(),
                path.strip_prefix(&self.root).unwrap_or(path).to_owned(),
                dirty,
            ));
        };
        if let Some(doc) = &self.document {
            file(doc.path(), &self.input, self.dirty(cx));
        }
        for buffer in &self.buffers {
            file(buffer.document.path(), &buffer.input, buffer.dirty(cx));
        }
        open.extend(self.active_work(cx));
        if !terms.is_empty() {
            open.retain(|target| target.includes(terms));
        }
        if filter.is_some() {
            return open;
        }
        let mut all = choices(query, recent);
        if query.is_empty() {
            all.extend(open);
            all
        } else {
            open.extend(all);
            open
        }
    }
    fn selection(&self, cx: &App) -> Option<&Destination> {
        self.palette_selection
            .as_ref()
            .filter(|(query, _)| query == self.commands.read(cx).value())
            .map(|(_, item)| item)
    }
    pub(super) fn move_result(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.palette_open || self.commands.read(cx).is_composing() {
            return;
        }
        let items = self.choices(cx);
        if items.is_empty() {
            return;
        }
        let n = items.len();
        let index = selected(&items, self.selection(cx)).map_or(0, |current| {
            if forward {
                (current + 1) % n
            } else {
                (current + n - 1) % n
            }
        });
        self.palette_scroll.scroll_to_item(index);
        self.palette_selection = Some((
            self.commands.read(cx).value().to_owned(),
            items[index].clone(),
        ));
        cx.notify();
    }
    fn select_tool(&mut self, target: Destination, w: &mut Window, cx: &mut Context<Self>) {
        if !self.palette_open
            || self.commands.read(cx).is_composing()
            || !self.choices(cx).iter().any(|t| t.same_target(&target))
        {
            return;
        }
        self.close_palette(w, cx);
        self.activate_destination(target, w, cx);
    }
    fn activate_destination(
        &mut self,
        target: Destination,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            Destination::Tool(pane, _) => {
                if pane != self.pane
                    || self.show_agent
                    || self.active_shell.is_some()
                    || self.show_services
                {
                    self.show_tool(pane, cx);
                }
            }
            Destination::File(_, path, _) => {
                if self.pane != Pane::Files {
                    self.show_tool(Pane::Files, cx);
                }
                if self.pane == Pane::Files && !self.git_busy {
                    self.show_agent = false;
                    self.show_services = false;
                    self.active_shell = None;
                    self.sync_shell_split(cx);
                    self.activate_file(self.root.join(path), w, cx);
                }
            }
            Destination::Session(id, ..) => {
                if self.git_busy {
                    return;
                }
                if let Some(index) = self.shells.iter().position(|tab| tab.entity_id() == id) {
                    self.active_shell = Some(index);
                    self.show_agent = false;
                    self.show_services = false;
                    self.sync_shell_split(cx);
                    let shell = self.shells[index].read(cx);
                    if shell.running()
                        && shell.command.is_none()
                        && shell.review_pane != Some(Pane::Vault)
                    {
                        w.focus(&shell.input.focus_handle(cx), cx);
                    } else {
                        w.focus(&self.focus, cx);
                    }
                    cx.notify();
                }
            }
            Destination::Role(_, _, index, ..) => {
                self.show_tool(Pane::Control, cx);
                if self.pane == Pane::Control {
                    self.mission.update(cx, |p, cx| p.select_role(index, cx));
                    w.focus(&self.focus, cx);
                }
            }
            Destination::Project(path) => self.change_root(path, cx),
            Destination::Search => {
                if self.pane != Pane::Files || self.show_agent {
                    self.show_tool(Pane::Files, cx);
                }
                if self.pane == Pane::Files && !self.show_agent {
                    launcher::Entry::Search.open(self, w, cx);
                }
            }
            Destination::Services => {
                if !self.show_services {
                    self.toggle_services(w, cx);
                } else {
                    w.focus(&self.service_command.focus_handle(cx), cx);
                }
            }
        }
    }
    pub(super) fn choose_first(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let items = self.choices(cx);
        if let Some(i) = selected(&items, self.selection(cx)) {
            self.select_tool(items[i].clone(), w, cx);
        }
    }

    pub(super) fn palette(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let matches = self.choices(cx);
        let active = selected(&matches, self.selection(cx));
        let active_label = active
            .map(|i| {
                format!(
                    "↑ ↓  {} / {} · {}",
                    i + 1,
                    matches.len(),
                    matches[i].title()
                )
            })
            .unwrap_or_default();
        let mut results = div()
            .id("command-results")
            .track_scroll(&self.palette_scroll)
            .overflow_y_scroll()
            .max_h(px(226.))
            .flex()
            .flex_col()
            .gap_1();
        if matches.is_empty() {
            results = results.child(locale::tr("No matching tools"));
        }
        for (index, target) in matches.into_iter().enumerate() {
            let mut title = target.title();
            if let Destination::Tool(pane, _) = &target {
                let (hint, _) = purpose(*pane);
                if !hint.is_empty() {
                    title.push_str(" · ");
                    title.push_str(locale::tr(hint));
                }
            }
            let category = locale::tr(target.category());
            let status = locale::tr(target.status());
            results = results.child(
                div()
                    .id(("palette-choice", index))
                    .role(Role::Button)
                    .aria_label(format!("{category} · {title} · {status}"))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_3()
                    .tab_index(0)
                    .focus_visible(super::keyboard_focus)
                    .cursor_pointer()
                    .rounded_md()
                    .bg(rgb(0x283440))
                    .px_3()
                    .py_1()
                    .max_w_full()
                    .truncate()
                    .when(active == Some(index), |d| {
                        d.text_color(rgb(MINT)).bg(rgb(0x204438))
                    })
                    .hover(|d| d.bg(rgb(0x354756)))
                    .child(
                        div()
                            .text_xs()
                            .w(px(115.))
                            .flex_none()
                            .truncate()
                            .child(category),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(div().text_xs().flex_none().child(status))
                    .on_click(cx.listener(move |s, _, w, cx| s.select_tool(target.clone(), w, cx))),
            );
        }
        div()
            .id("tool-search")
            .flex()
            .flex_col()
            .p_3()
            .gap_2()
            .text_sm()
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(locale::tr("# open work · @ projects"))
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .h(px(32.))
                            .bg(rgb(0x17232b))
                            .child(self.commands.clone()),
                    )
                    .child(
                        button("Esc").on_click(cx.listener(|s, _, w, cx| s.close_palette(w, cx))),
                    ),
            )
            .child(div().text_color(rgb(MUTED)).truncate().child(active_label))
            .child(results)
            .child(self.window_tools(cx))
    }
}

#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Workspace {
    pub(super) fn fixture_jump(&mut self, query: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.toggle_palette(w, cx);
        self.commands
            .update(cx, |input, cx| input.set(query.to_owned(), cx));
        let items = self.choices(cx);
        assert_eq!(items.len(), 1, "{query}");
        self.choose_first(w, cx);
        assert!(!self.palette_open);
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn project_filter_and_selection_survive_reordering() {
        use super::{Destination, choices, selected};
        let a = std::path::PathBuf::from("team/서울/web");
        let b = std::path::PathBuf::from("team/b/web");
        let item = Destination::Project(a.clone());
        let rows = choices("@ web", &[b.clone(), a.clone()]);
        assert_eq!(selected(&rows, Some(&item)), Some(1));
        assert_eq!(
            selected(&choices("@ web", &[a.clone(), b.clone()]), Some(&item)),
            Some(0)
        );
        assert_eq!(selected(&choices("@ web", &[b]), Some(&item)), None);
        assert_eq!(choices("@ 서울 web", &[a]).len(), 1);
        assert_eq!(selected(&[], None), None);
    }
    #[test]
    fn task_terms_find_one_tool_and_respect_project_only_search() {
        use super::{Destination, Pane, choices};
        assert!(matches!(
            choices("Services", &[]).first(),
            Some(Destination::Services)
        ));
        assert!(matches!(
            choices("History", &[]).first(),
            Some(Destination::Tool(Pane::History, _))
        ));
        for (query, expected) in [
            ("MCP", Pane::Extensions),
            ("Craft PNG", Pane::Extensions),
            ("Ollama", Pane::Providers),
            ("agy", Pane::Providers),
            ("tokens budget", Pane::Usage),
            ("Git diff", Pane::Source),
            ("WebDAV", Pane::Backups),
            ("Codex resume", Pane::Recovery),
        ] {
            let found = choices(query, &[]);
            assert!(
                matches!(found.as_slice(),[Destination::Tool(pane,_)] if *pane==expected),
                "{query}"
            );
            assert!(choices(&format!("@{query}"), &[]).is_empty());
        }
    }

    #[test]
    fn mixed_language_terms_and_unique_destinations() {
        use super::{TOOLS, matches};
        assert!(matches("프로 git", "Git projects", "Git 프로젝트"));
        assert!(!matches("Git missing", "Git projects", "Git 프로젝트"));
        for (i, (pane, label)) in TOOLS.iter().enumerate() {
            assert!(
                !TOOLS[..i]
                    .iter()
                    .any(|(other, name)| pane == other || label == name)
            );
        }
    }
}
