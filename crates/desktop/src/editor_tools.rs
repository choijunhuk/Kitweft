use super::*;
use kitweft_core::lsp;
use kitweft_core::search::Replacement;
use kitweft_core::syntax;
use kitweft_core::tab_restore;

impl Workspace {
    pub(super) fn track_test_input(&mut self, field: &Entity<TextInput>, cx: &mut Context<Self>) {
        if !self.source.read(cx).watching_edits() {
            return;
        }
        let dirty = if self.input == *field {
            self.dirty(cx)
        } else {
            self.buffers
                .iter()
                .any(|tab| tab.input == *field && tab.dirty(cx))
        };
        if dirty {
            self.source.update(cx, |s, cx| s.sync_unsaved(true, cx));
        }
    }

    pub(super) fn tree_sitter_highlight(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            self.notice = "Another check is running".into();
            cx.notify();
            return;
        }
        if self.dirty(cx) {
            self.notice = "Save the file before using Tree-sitter".into();
            cx.notify();
            return;
        }
        let Some(doc) = &self.document else { return };
        let root = self.root.clone();
        let path = doc.path().to_owned();
        let job_path = path.clone();
        let saved = doc.text().to_owned();
        let job_saved = saved.clone();
        let request = self.request;
        self.checking = true;
        self.notice = "Running installed Tree-sitter on the saved file…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            syntax::highlight(
                &root,
                &job_path,
                &job_saved,
                true,
                std::time::Duration::from_secs(10),
            )
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.checking = false;
                if s.request != request
                    || s.document.as_ref().is_none_or(|d| d.path() != path)
                    || s.dirty(cx)
                {
                    s.notice = "File changed · run Tree-sitter again".into();
                    cx.notify();
                    return;
                }
                s.notice = match result {
                    Ok(spans) => {
                        if s.input
                            .update(cx, |i, cx| i.apply_external_syntax(&saved, spans, cx))
                        {
                            "Tree-sitter colors applied to saved source".into()
                        } else {
                            "Editor changed · run Tree-sitter again".into()
                        }
                    }
                    Err(e) => format!("Tree-sitter unavailable · {e} · using built-in colors"),
                };
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn toggle_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.show_agent || self.pane != Pane::Files {
            return;
        }
        self.searching = !self.searching;
        let field = if self.searching {
            &self.query
        } else {
            &self.input
        };
        if !self.searching && self.document.is_none() {
            w.focus(&self.focus, cx);
        } else {
            w.focus(&field.focus_handle(cx), cx);
        }
        cx.notify();
    }
    fn search(&mut self, back: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.query.read(cx).is_composing() {
            return;
        }
        let query = self.query.read(cx).value().to_owned();
        let found = self.input.update(cx, |i, cx| i.find(&query, back, w, cx));
        self.notice = if found { "Match selected" } else { "No match" }.into();
        cx.notify();
    }
    pub(super) fn search_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("find-panel")
            .overflow_x_scroll()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .child(
                div()
                    .h(px(26.))
                    .min_w(px(150.))
                    .flex_1()
                    .bg(rgb(0x17232b))
                    .child(self.query.clone()),
            )
            .when(self.document.is_some(), |d| {
                d.child(
                    button("Previous").on_click(cx.listener(|s, _, w, cx| s.search(true, w, cx))),
                )
                .child(button("Next").on_click(cx.listener(|s, _, w, cx| s.search(false, w, cx))))
                .child(
                    div()
                        .h(px(26.))
                        .w(px(130.))
                        .bg(rgb(0x17232b))
                        .child(self.replacement.clone()),
                )
                .child(
                    button("Preview replace")
                        .on_click(cx.listener(|s, _, _, cx| s.preview_replace(cx))),
                )
                .child(
                    button("Apply replace")
                        .on_click(cx.listener(|s, _, _, cx| s.apply_replace(cx))),
                )
            })
            .child(
                button("Search project")
                    .on_click(cx.listener(|s, _, _, cx| s.search_project(false, cx))),
            )
            .child(
                button("Compare matches")
                    .on_click(cx.listener(|s, _, _, cx| s.prepare_candidates(cx))),
            )
            .child(
                button("Update local index")
                    .on_click(cx.listener(|s, _, _, cx| s.update_index(cx))),
            )
            .when(self.search_index.is_some(), |d| {
                d.child(
                    button("Search index")
                        .on_click(cx.listener(|s, _, _, cx| s.search_project(true, cx))),
                )
            })
            .when(
                self.document
                    .as_ref()
                    .is_some_and(|d| d.path().extension().is_some_and(|e| e == "rs")),
                |bar| {
                    bar.child(button("Trust & find definition").on_click(
                        cx.listener(|s, _, _, cx| s.navigate(lsp::Navigation::Definition, cx)),
                    ))
                    .child(
                        button("Trust & preview rename").on_click(cx.listener(|s, _, _, cx| {
                            if !s.replacement.read(cx).is_composing() {
                                let name = s.replacement.read(cx).value().trim().to_owned();
                                s.navigate(lsp::Navigation::Rename(name), cx);
                            }
                        })),
                    )
                    .child(button("Trust & complete").on_click(
                        cx.listener(|s, _, _, cx| s.navigate(lsp::Navigation::Completion, cx)),
                    ))
                    .child(button("Trust & find references").on_click(
                        cx.listener(|s, _, _, cx| s.navigate(lsp::Navigation::References, cx)),
                    ))
                },
            )
            .child(button("Done").on_click(cx.listener(|s, _, w, cx| s.toggle_search(w, cx))))
    }
    fn preview_replace(&mut self, cx: &mut Context<Self>) {
        if self.query.read(cx).is_composing()
            || self.replacement.read(cx).is_composing()
            || self.dirty(cx)
        {
            self.notice = "Save the file and finish composition before replacement".into();
            cx.notify();
            return;
        }
        let Some(doc) = &self.document else { return };
        let query = self.query.read(cx).value();
        let replacement = self.replacement.read(cx).value();
        self.replacement_preview = None;
        match Replacement::preview(&self.root, doc.path(), doc.text(), query, replacement) {
            Ok(preview) => {
                self.notice = format!(
                    "{} replacements previewed · Apply replace to save",
                    preview.count
                );
                self.replacement_preview = Some(preview);
            }
            Err(error) => self.notice = error.to_string(),
        }
        cx.notify();
    }
    fn apply_replace(&mut self, cx: &mut Context<Self>) {
        if self.dirty(cx)
            || self.query.read(cx).is_composing()
            || self.replacement.read(cx).is_composing()
        {
            self.notice = "Save the file and finish composition before replacement".into();
            cx.notify();
            return;
        }
        let Some(preview) = self.replacement_preview.take() else {
            self.notice = "Preview replacement first".into();
            cx.notify();
            return;
        };
        let query = self.query.read(cx).value();
        let replacement = self.replacement.read(cx).value();
        if !self
            .document
            .as_ref()
            .is_some_and(|doc| preview.matches(doc, query, replacement))
        {
            self.notice = "Replacement changed · preview again".into();
        } else if preview.count == 0 {
            self.notice = "No matching text to replace".into();
        } else {
            let count = preview.count;
            match preview.apply() {
                Ok(saved) => {
                    self.input
                        .update(cx, |editor, cx| editor.set(saved.text().to_owned(), cx));
                    self.document = Some(saved);
                    self.matches.clear();
                    self.diagnostics.clear();
                    self.notice = format!("Replaced {count} matches");
                }
                Err(error) => self.notice = format!("Replacement refused · {error}"),
            }
        }
        cx.notify();
    }
    fn navigate(&mut self, kind: lsp::Navigation, cx: &mut Context<Self>) {
        if self.finding || self.checking || !self.can_leave(cx) {
            return;
        }
        let Some(doc) = self.document.as_ref() else {
            return;
        };
        let root = self.root.clone();
        let path = doc.path().to_owned();
        let source = doc.text().to_owned();
        let offset = self.input.read(cx).cursor_offset();
        let request = self.request;
        self.rename = None;
        self.completions.clear();
        self.finding = true;
        self.matches.clear();
        self.notice = "Looking up saved source with rust-analyzer…".into();
        cx.notify();
        let label = format!("{kind:?}");
        let task = cx.background_executor().spawn(async move {
            let result = lsp::navigate(
                &root,
                &path,
                &source,
                offset,
                kind,
                true,
                std::time::Duration::from_secs(45),
            )?;
            if Document::open(&root, &path)?.text() != source {
                return Err(std::io::Error::other("Source changed · run lookup again"));
            }
            Ok((result, path, source))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.finding = false;
                cx.notify();
                if request != s.request
                    || s.document.is_none()
                    || s.dirty(cx)
                    || s.input.read(cx).cursor_offset() != offset
                {
                    s.notice = "Source or cursor changed · run lookup again".into();
                    return;
                }
                let result = result.and_then(|(result, path, source)| {
                    if !s
                        .document
                        .as_ref()
                        .is_some_and(|doc| doc.path() == path && doc.text() == source)
                    {
                        return Err(std::io::Error::other(
                            "Active file changed · run lookup again",
                        ));
                    }
                    Ok(result)
                });
                match result {
                    Ok(lsp::Lookup::Rename(plan)) => {
                        s.notice =
                            "Review every rename location. Apply changes the buffer only.".into();
                        if let Some(doc) = &s.document {
                            s.rename = Some((request, doc.path().to_owned(), plan));
                        }
                    }
                    Ok(lsp::Lookup::Completions(items)) => {
                        s.notice = format!(
                            "{} plain-text completions · choose one to edit",
                            items.len()
                        );
                        s.completions = items;
                    }
                    Ok(lsp::Lookup::Locations(matches)) => {
                        s.notice = format!(
                            "{label} · {} matches · {} skipped{}",
                            matches.hits.len(),
                            matches.skipped,
                            if matches.limited { " · limited" } else { "" }
                        );
                        s.matches = matches.hits;
                    }
                    Err(error) => s.notice = error.to_string(),
                }
            });
        })
        .detach();
    }

    pub(super) fn rename_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut preview = div()
            .id("rename-plan")
            .max_h(px(140.))
            .overflow_y_scroll()
            .text_sm()
            .p_2();
        if let Some((_, _, plan)) = &self.rename {
            preview = preview
                .child(format!(
                    "{} → {} · {} edits · lines {:?}",
                    plan.original,
                    plan.replacement,
                    plan.rows.len(),
                    plan.rows
                ))
                .child(
                    button("Apply rename").on_click(cx.listener(move |s, _, w, cx| {
                        if let Some((revision, path, plan)) = s.rename.take() {
                            if !same_rename_target(
                                revision,
                                &path,
                                s.request,
                                s.document.as_ref().map(Document::path),
                            ) || s.dirty(cx)
                                || s.input.read(cx).value() != plan.before
                                || s.replacement.read(cx).is_composing()
                                || s.replacement.read(cx).value().trim() != plan.replacement
                            {
                                s.notice = "Editor or name changed. Preview again.".into();
                            } else {
                                s.input
                                    .update(cx, |field, cx| field.revert(&plan.updated, w, cx));
                                s.notice = "Renamed in buffer · review before saving".into();
                                w.focus(&s.input.focus_handle(cx), cx);
                            }
                            cx.notify();
                        }
                    })),
                )
                .child(button("Cancel rename").on_click(cx.listener(|s, _, _, cx| {
                    s.rename = None;
                    cx.notify();
                })));
        }
        preview
    }

    pub(super) fn completion_choices(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = div()
            .id("rust-completions")
            .h(px(34.))
            .flex()
            .gap_2()
            .overflow_x_scroll();
        let revision = self.request;
        for (index, item) in self.completions.iter().enumerate() {
            let item = item.clone();
            row = row.child(
                div()
                    .id(("completion", index))
                    .role(Role::Button)
                    .aria_label(item.insert.clone())
                    .tab_index(0)
                    .focus_visible(super::keyboard_focus)
                    .cursor_pointer()
                    .px_2()
                    .flex_none()
                    .child(item.insert.clone())
                    .on_click(cx.listener(move |s, _, w, cx| {
                        let valid = revision == s.request
                            && s.document.is_some()
                            && !s.dirty(cx)
                            && s.completions.get(index) == Some(&item);
                        s.completions.clear();
                        if valid && s.input.update(cx, |field, cx| field.complete(&item, w, cx)) {
                            s.notice = "Suggestion inserted · review before saving".into();
                            w.focus(&s.input.focus_handle(cx), cx);
                        } else {
                            s.notice = "Editor changed · request completions again".into();
                        }
                        cx.notify();
                    })),
            );
        }
        row
    }

    pub(super) fn diagnose(&mut self, cx: &mut Context<Self>) {
        if self.checking || self.finding || !self.can_leave(cx) {
            return;
        }
        let Some(doc) = &self.document else { return };
        let saved = doc.text().to_owned();
        let root = self.root.clone();
        let path = doc.path().to_owned();
        let request = self.request;
        self.checking = true;
        self.diagnostics.clear();
        self.notice = "Running rust-analyzer on saved source…".into();
        cx.notify();
        let work = cx.background_executor().spawn(async move {
            let result = lsp::diagnostics(&root, &path, true, std::time::Duration::from_secs(35));
            let unchanged = Document::open(&root, &path).is_ok_and(|d| d.text() == saved);
            (result, unchanged)
        });
        cx.spawn(async move |this, cx| {
            let (result, unchanged) = work.await;
            let _ = this.update(cx, |s, cx| {
                s.checking = false;
                cx.notify();
                if s.request != request || s.document.is_none() {
                    return;
                }
                if !unchanged || s.dirty(cx) {
                    s.notice = "Document changed · Run diagnostics again".into();
                    return;
                }
                match result {
                    Ok(rows) => {
                        s.notice = format!("rust-analyzer returned {} diagnostics", rows.len());
                        let Some(doc) = s.document.as_ref() else {
                            return;
                        };
                        let lines = doc.text().split('\n').collect::<Vec<_>>();
                        s.diagnostics = rows
                            .into_iter()
                            .map(|r| {
                                let col = lines
                                    .get(r.line.saturating_sub(1) as usize)
                                    .map_or(r.column as usize, |line| {
                                        display_column(line, r.column)
                                    });
                                let label = format!("{}:{}    {}", r.line, col, r.message);
                                let severity = match r.severity {
                                    1 => "error",
                                    2 => "warning",
                                    4 => "hint",
                                    _ => "info",
                                };
                                (
                                    label,
                                    kitweft_core::ide_bridge::Diagnostic {
                                        line: r.line,
                                        column: r.column,
                                        severity: severity.into(),
                                        message: r.message,
                                    },
                                )
                            })
                            .collect();
                    }
                    Err(e) => s.notice = format!("rust-analyzer · {e}"),
                }
            });
        })
        .detach();
    }
}

fn display_column(line: &str, utf16_column: u32) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let mut remaining = utf16_column.saturating_sub(1) as usize;
    let mut column = 1;
    for grapheme in line.graphemes(true) {
        let n = grapheme.encode_utf16().count();
        if n > remaining {
            break;
        }
        remaining -= n;
        column += 1;
    }
    column
}

fn same_rename_target(revision: u64, original: &Path, current: u64, path: Option<&Path>) -> bool {
    revision == current && path == Some(original)
}

fn secondary_index<'a>(
    active: &Path,
    secondary: &Path,
    tabs: impl Iterator<Item = &'a Path>,
) -> Option<usize> {
    if active == secondary {
        return None;
    }
    tabs.into_iter().position(|p| p == secondary)
}

pub(super) struct Buffer {
    pub document: Document,
    pub input: Entity<TextInput>,
}
impl Buffer {
    pub fn dirty(&self, cx: &App) -> bool {
        self.input.read(cx).value() != self.document.text() || self.input.read(cx).is_composing()
    }
}

impl Workspace {
    pub(super) fn remember_tabs(&mut self, cx: &mut Context<Self>) {
        if self.dirty(cx) || self.buffers.iter().any(|b| b.dirty(cx)) {
            self.notice = "Save all editor tabs before remembering paths".into();
        } else if let Some(active) = &self.document {
            let mut paths = self
                .buffers
                .iter()
                .map(|b| b.document.path().to_owned())
                .collect::<Vec<_>>();
            paths.push(active.path().to_owned());
            paths.retain(|path| path == active.path() || path.is_file());
            self.notice = match tab_restore::remember(
                &self.root,
                &paths,
                active.path(),
                self.split_document
                    .as_deref()
                    .filter(|p| paths.iter().any(|tab| tab == p)),
            ) {
                Ok(()) => format!(
                    "Remembered {} file paths · contents were not saved",
                    paths.len()
                ),
                Err(e) => e.to_string(),
            };
        } else {
            self.notice = "Open a file before remembering tabs".into();
        }
        cx.notify();
    }
    pub(super) fn restore_tabs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.dirty(cx) || self.buffers.iter().any(|b| b.dirty(cx)) {
            self.notice = "Save all editor tabs before restoring paths".into();
            cx.notify();
            return;
        }
        match tab_restore::restore(&self.root) {
            Ok(tab_restore::Layout {
                paths,
                active,
                split,
            }) => {
                self.split_document = None;
                let mut failed = 0;
                for path in paths {
                    if path.metadata().is_ok_and(|m| m.len() > 2 * 1024 * 1024)
                        || Document::open(&self.root, &path).is_err()
                    {
                        failed += 1;
                        continue;
                    }
                    self.activate_file(path.clone(), w, cx);
                    if self.document.as_ref().is_none_or(|doc| doc.path() != path) {
                        failed += 1;
                    }
                }
                if active.metadata().is_ok_and(|m| m.len() <= 2 * 1024 * 1024)
                    && Document::open(&self.root, &active).is_ok()
                {
                    self.activate_file(active, w, cx);
                } else {
                    failed += 1;
                }
                self.split_document =
                    split.filter(|path| self.buffers.iter().any(|b| b.document.path() == path));
                self.notice = if failed == 0 {
                    "Restored available editor tabs · no commands or AI sessions restarted".into()
                } else {
                    format!("Restored available editor tabs · {failed} file(s) could not open")
                };
            }
            Err(e) => self.notice = e.to_string(),
        }
        cx.notify();
    }
    fn park(&mut self) {
        if let Some(document) = self.document.take() {
            self.buffers.push(Buffer {
                document,
                input: self.input.clone(),
            });
        }
    }

    pub(super) fn activate_file(&mut self, path: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        if self.inline.is_some() {
            self.notice = "Finish or cancel the inline edit first.".into();
            cx.notify();
            return;
        }
        if self.input.read(cx).is_composing()
            || self
                .secondary_index()
                .is_some_and(|i| self.buffers[i].input.read(cx).is_composing())
        {
            self.notice = "Finish text composition first.".into();
            cx.notify();
            return;
        }
        if self.document.as_ref().is_some_and(|d| d.path() == path) {
            w.focus(&self.input.focus_handle(cx), cx);
            return;
        }
        let next = if let Some(idx) = self.buffers.iter().position(|b| b.document.path() == path) {
            self.buffers.remove(idx)
        } else {
            let doc = match Document::open(&self.root, &path) {
                Ok(doc) => doc,
                Err(e) => {
                    self.notice = e.to_string();
                    cx.notify();
                    return;
                }
            };
            let input = cx.new(|cx| TextInput::new(cx, "Code editor"));
            input.update(cx, |editor, cx| {
                editor.set_language(
                    path.extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or_default(),
                    cx,
                );
                editor.set(doc.text().to_owned(), cx);
            });
            cx.observe(&input, |s, field, cx| {
                if let Some(message) = field.read(cx).edit_feedback() {
                    s.notice = message.into();
                }
                s.track_test_input(&field, cx);
                if s.input == field && s.dirty(cx) {
                    s.rename = None;
                    s.completions.clear();
                    s.diagnostics.clear()
                }
                cx.notify();
            })
            .detach();
            Buffer {
                document: doc,
                input,
            }
        };
        if self.split_document.as_ref() == Some(&path) {
            self.split_document = self.document.as_ref().map(|doc| doc.path().to_owned());
        }
        self.rename = None;
        self.completions.clear();
        self.park();
        self.replacement_preview = None;
        self.request += 1;
        self.lines.clear();
        self.changes.clear();
        self.diagnostics.clear();
        self.searching = false;
        self.title = path
            .strip_prefix(&self.root)
            .unwrap_or(&path)
            .display()
            .to_string();
        self.input = next.input;
        self.document = Some(next.document);
        self.notice.clear();
        w.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn close_active(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_leave(cx) {
            return;
        }
        if self
            .secondary_index()
            .is_some_and(|i| self.buffers[i].input.read(cx).is_composing())
        {
            self.notice = "Finish text composition first.".into();
            cx.notify();
            return;
        }
        self.document = None;
        if let Some(buffer) = self.buffers.last() {
            self.activate_file(buffer.document.path().to_owned(), w, cx);
        } else {
            self.overview();
            cx.notify();
        }
    }

    fn secondary_index(&self) -> Option<usize> {
        secondary_index(
            self.document.as_ref()?.path(),
            self.split_document.as_deref()?,
            self.buffers.iter().map(|b| b.document.path()),
        )
    }

    fn save_secondary(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.secondary_index() else {
            return;
        };
        let tab = &mut self.buffers[index];
        let input = tab.input.read(cx);
        self.notice = if input.is_composing() {
            "Finish composing before saving.".into()
        } else if input.value() == tab.document.text() {
            "No changes in the second editor".into()
        } else {
            match tab.document.save(input.value()) {
                Ok(()) => "Second editor saved".into(),
                Err(e) => format!("Save blocked · {e}"),
            }
        };
        cx.notify();
    }

    pub(super) fn save_focused(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.pane == Pane::Large
            && !self.show_agent
            && !self.palette_open
            && self.active_shell.is_none()
            && !self.show_services
            && let Some(view) = &self.large
        {
            view.update(cx, |editor, cx| editor.save(cx));
            return;
        }
        if self.pane != Pane::Files
            || self.show_agent
            || self.palette_open
            || self.document.is_none()
        {
            self.notice = "Select an editor before saving.".into();
            cx.notify();
            return;
        }
        if self
            .secondary_index()
            .is_some_and(|index| self.buffers[index].input.focus_handle(cx).is_focused(w))
        {
            self.save_secondary(cx);
        } else if self.active_shell.is_none() && !self.show_services
            || self.input.focus_handle(cx).is_focused(w)
        {
            self.save(cx);
        } else {
            self.notice = "Focus the editor you want to save.".into();
            cx.notify();
        }
    }

    pub(super) fn editor_area(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut area = div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(div().flex_1().min_w_0().h_full().child(self.input.clone()));
        if let Some(index) = self.secondary_index() {
            let tab = &self.buffers[index];
            let path = tab.document.path();
            let title = format!(
                "{}{}",
                if tab.dirty(cx) { "● " } else { "" },
                path.strip_prefix(&self.root).unwrap_or(path).display()
            );
            area = area.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_l_1()
                    .border_color(rgb(EDGE))
                    .child(
                        div()
                            .h(px(36.))
                            .px_2()
                            .gap_2()
                            .flex()
                            .items_center()
                            .text_sm()
                            .child(div().flex_1().truncate().child(title))
                            .child(
                                button("Save right")
                                    .on_click(cx.listener(|s, _, _, cx| s.save_secondary(cx))),
                            )
                            .child(button("Unsplit").on_click(cx.listener(|s, _, w, cx| {
                                if s.secondary_index()
                                    .is_some_and(|i| s.buffers[i].input.read(cx).is_composing())
                                {
                                    return;
                                }
                                s.split_document = None;
                                w.focus(&s.input.focus_handle(cx), cx);
                                cx.notify();
                            }))),
                    )
                    .child(div().flex_1().min_h_0().child(tab.input.clone())),
            );
        }
        area
    }

    pub(super) fn editor_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = div()
            .id("buffers")
            .h(px(36.))
            .flex_none()
            .overflow_x_scroll()
            .flex()
            .items_center()
            .px_3()
            .gap_2();
        for (i, buffer) in self.buffers.iter().enumerate() {
            let path = buffer.document.path().to_owned();
            let name = path
                .strip_prefix(&self.root)
                .unwrap_or(&path)
                .display()
                .to_string();
            let split = path.clone();
            let title = format!("{}{}", if buffer.dirty(cx) { "● " } else { "" }, name);
            row = row.child(
                div()
                    .id(("buffer", i))
                    .flex_none()
                    .cursor_pointer()
                    .p_1()
                    .text_sm()
                    .rounded_md()
                    .text_color(rgb(MUTED))
                    .hover(|s| s.bg(rgb(0x26343d)))
                    .child(title)
                    .on_click(cx.listener(move |s, _, w, cx| s.activate_file(path.clone(), w, cx))),
            );
            if self.document.is_some() && self.split_document.as_ref() != Some(&split) {
                row = row.child(
                    div()
                        .id(("split-file", i))
                        .child(
                            button("Split right").on_click(cx.listener(move |s, _, _, cx| {
                                if s.input.read(cx).is_composing()
                                    || s.secondary_index().is_some_and(|index| {
                                        s.buffers[index].input.read(cx).is_composing()
                                    })
                                {
                                    return;
                                }
                                s.split_document = Some(split.clone());
                                cx.notify();
                            })),
                        ),
                );
            }
        }
        row
    }

    fn update_index(&mut self, cx: &mut Context<Self>) {
        if self.finding || self.checking {
            return;
        }
        self.finding = true;
        self.notice = "Updating the local SQLite index from saved files…".into();
        cx.notify();
        let root = self.root.clone();
        let job = cx.background_executor().spawn(async move {
            let db = kitweft_core::search_index::local_path(&root)?;
            let report = kitweft_core::search_index::update(&root, &db)?;
            let bytes = db.metadata()?.len();
            Ok::<_, std::io::Error>((db, report, bytes))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.finding = false;
                match result {
                    Ok((db, report, bytes)) => {
                        s.search_index = Some(db);
                        s.notice = format!(
                            "Local index · {} updated · {} unchanged · {} skipped · {:.1} MiB{}",
                            report.indexed,
                            report.unchanged,
                            report.skipped,
                            bytes as f64 / 1048576.,
                            if report.limited {
                                " · partial index"
                            } else {
                                ""
                            }
                        );
                    }
                    Err(e) => {
                        s.search_index = None;
                        s.notice = e.to_string();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn search_project(&mut self, indexed: bool, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().to_owned();
        if self.query.read(cx).is_composing() || self.finding {
            return;
        }
        let root = self.root.clone();
        self.rename = None;
        self.completions.clear();
        self.finding = true;
        self.matches.clear();
        self.notice = "Searching saved files…".into();
        cx.notify();
        let lookup = query.clone();
        let db = self.search_index.clone().filter(|_| indexed);
        let job = cx.background_executor().spawn(async move {
            let symbol = lookup.strip_prefix("symbol:");
            if let Some(db) = db {
                let result = kitweft_core::search_index::query(
                    &root,
                    &db,
                    symbol.map_or(lookup.as_str(), str::trim),
                    symbol.is_some(),
                )?;
                return Ok::<_, std::io::Error>((result.matches, Some(result.stale_files)));
            }
            let found = if let Some(name) = symbol {
                kitweft_core::search::symbols(&root, name.trim())?
            } else {
                kitweft_core::search::search(&root, &lookup)?
            };
            Ok((found, None))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.finding = false;
                cx.notify();
                if s.query.read(cx).value() != query {
                    s.notice = "Query changed · search again".into();
                    return;
                }
                match result {
                    Ok((list, stale)) => {
                        s.notice = format!(
                            "{} matches · {} skipped{}",
                            list.hits.len(),
                            list.skipped,
                            if list.limited {
                                " · search limit reached"
                            } else {
                                ""
                            }
                        );
                        if let Some(count) = stale {
                            s.notice.push_str(&format!(
                                " · indexed search · {count} changed files checked directly"
                            ));
                        }
                        s.matches = list.hits;
                    }
                    Err(e) => s.notice = e.to_string(),
                }
            });
        })
        .detach();
    }

    pub(super) fn search_results(&self, cx: &mut Context<Self>) -> impl IntoElement {
        uniform_list(
            "results",
            self.matches.len(),
            cx.processor(|s, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|i| {
                        s.matches.get(i).map(|item| {
                            let path = item.path.clone();
                            let title = format!(
                                "{}:{}   {}",
                                path.strip_prefix(&s.root).unwrap_or(&path).display(),
                                item.line,
                                item.preview
                            );
                            let bytes = item.range.clone();
                            let needle = item.matched.clone();
                            div()
                                .id(("hit", i))
                                .cursor_pointer()
                                .h(px(27.))
                                .text_sm()
                                .px_3()
                                .hover(|d| d.bg(rgb(0x203933)))
                                .child(div().truncate().child(title))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.activate_file(path.clone(), w, cx);
                                    if s.document.as_ref().is_some_and(|d| d.path() == path) {
                                        if !s.input.update(cx, |editor, cx| {
                                            editor.select_match(bytes.clone(), &needle, w, cx)
                                        }) {
                                            s.notice = "File changed · search again".into()
                                        }
                                        s.searching = true;
                                        cx.notify();
                                    }
                                }))
                        })
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .h(px(135.))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rename_is_bound_to_the_file_and_generation() {
        use std::path::Path;
        let a = Path::new("a.rs");
        assert!(super::same_rename_target(2, a, 2, Some(a)));
        assert!(!super::same_rename_target(2, a, 3, Some(a)));
        assert!(!super::same_rename_target(2, a, 2, Some(Path::new("b.rs"))));
    }

    #[::core::prelude::v1::test]
    fn split_uses_a_distinct_open_tab_even_after_reordering() {
        use std::path::Path;
        let a = Path::new("a");
        let b = Path::new("b");
        let c = Path::new("c");
        assert_eq!(super::secondary_index(a, b, [c, b].into_iter()), Some(1));
        assert_eq!(super::secondary_index(a, b, [b, c].into_iter()), Some(0));
        assert_eq!(super::secondary_index(a, a, [a, b].into_iter()), None);
        assert_eq!(super::secondary_index(a, b, [c].into_iter()), None);
    }
    #[::core::prelude::v1::test]
    fn unicode_positions() {
        assert_eq!(super::display_column("🦀 hello", 4), 3);
        assert_eq!(super::display_column("a\u{301}한글", 3), 2);
        assert_eq!(super::display_column("🦀", 2), 1);
    }
}
