use super::*;
use kitweft_core::search_index::{self, SemanticHit, SemanticReview};

pub(super) struct Semantic {
    model: Entity<TextInput>,
    query: Entity<TextInput>,
    files: Entity<TextInput>,
    reviewed: Option<SemanticReview>,
    results: Vec<SemanticHit>,
    pub(super) busy: bool,
}

fn paths(root: &Path, input: &str) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for line in input.lines().filter(|s| !s.trim().is_empty()) {
        let relative = Path::new(line);
        if paths.len() >= 8
            || line.chars().any(char::is_control)
            || !relative
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err("Use one to eight relative project paths, one per line.".into());
        }
        let path = root.join(relative);
        if paths.contains(&path) {
            return Err("Duplicate file".into());
        }
        paths.push(path);
    }
    if paths.is_empty() {
        return Err("Choose saved files to compare".into());
    }
    Ok(paths)
}
impl Semantic {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            model: cx.new(|cx| TextInput::command(cx, "Model")),
            query: cx.new(|cx| TextInput::command(cx, "Query")),
            files: cx.new(|cx| TextInput::new(cx, "Project files")),
            reviewed: None,
            results: vec![],
            busy: false,
        }
    }
    fn matches(&self, root: &Path, review: &SemanticReview, cx: &App) -> bool {
        ![&self.model, &self.query, &self.files]
            .iter()
            .any(|f| f.read(cx).is_composing())
            && self.query.read(cx).value() == review.query
            && self.model.read(cx).value() == review.model
            && paths(root, self.files.read(cx).value())
                .is_ok_and(|files| files.iter().eq(review.excerpts.iter().map(|(p, _)| p)))
    }
}
impl Workspace {
    pub(super) fn prepare_candidates(&mut self, cx: &mut Context<Self>) {
        if self.semantic.busy || self.finding || self.query.read(cx).is_composing() {
            return;
        }
        if !self.semantic.files.read(cx).value().is_empty()
            || !self.semantic.query.read(cx).value().is_empty()
        {
            self.notice = "Clear the current semantic search before replacing it.".into();
            cx.notify();
            return;
        }
        let mut files = Vec::new();
        for hit in &self.matches {
            if let Some(name) = hit
                .path
                .strip_prefix(&self.root)
                .ok()
                .and_then(Path::to_str)
                && !name.chars().any(char::is_control)
                && !files.contains(&name)
            {
                files.push(name);
            }
            if files.len() == 8 {
                break;
            }
        }
        let text = files.join("\n");
        let query = self.query.read(cx).value().to_owned();
        self.show_tool(Pane::Semantic, cx);
        if self.pane != Pane::Semantic {
            return;
        }
        self.semantic
            .files
            .update(cx, |field, cx| field.set(text, cx));
        self.semantic
            .query
            .update(cx, |field, cx| field.set(query, cx));
        self.notice = "Review the candidate list and enter a local embedding model.".into();
        cx.notify();
    }
    fn review_search(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.semantic;
        if state.busy
            || [&state.query, &state.files, &state.model]
                .iter()
                .any(|f| f.read(cx).is_composing())
        {
            return;
        }
        state.reviewed = None;
        state.results.clear();
        let result = paths(&self.root, state.files.read(cx).value()).and_then(|files| {
            if self
                .buffers
                .iter()
                .any(|b| b.dirty(cx) && files.iter().any(|f| f == b.document.path()))
            {
                return Err("Save the selected tabs before searching".into());
            }
            search_index::prepare(
                &self.root,
                state.query.read(cx).value(),
                state.model.read(cx).value(),
                &files,
            )
            .map_err(|e| e.to_string())
        });
        self.notice = match result {
            Ok(review) => {
                state.reviewed = Some(review);
                "Check all text before sending to the local service".into()
            }
            Err(e) => e,
        };
        cx.notify();
    }
    fn confirm_search(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.semantic;
        if state.busy {
            return;
        }
        let Some(review) = state.reviewed.take() else {
            return;
        };
        if !state.matches(&self.root, &review, cx) {
            self.notice = "Search changed. Review again.".into();
            cx.notify();
            return;
        }
        state.busy = true;
        let root = self.root.clone();
        self.notice = "Comparing reviewed files…".into();
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let result = search_index::execute(&root, &review);
            (review, result)
        });
        cx.spawn(async move |this, cx| {
            let (review, result) = job.await;
            let _ = this.update(cx, |s, cx| {
                s.semantic.busy = false;
                if !s.semantic.matches(&s.root, &review, cx) {
                    s.notice = "Input changed. Results discarded.".into();
                } else {
                    s.notice = match result {
                        Ok(hits) => {
                            s.semantic.results = hits;
                            s.semantic.reviewed = Some(review);
                            "Ranked by local similarity".into()
                        }
                        Err(e) => e.to_string(),
                    };
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn semantic_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.semantic;
        let mut panel=div().id("semantic-panel").flex().flex_col().gap_2().size_full().overflow_y_scroll().p_4().text_sm()
            .child(super::locale::tr("Semantic search · local Ollama at 127.0.0.1:11434"))
            .child(super::locale::tr("Embedding model already installed locally")).child(div().h(px(34.)).child(s.model.clone()))
            .child(super::locale::tr("Query")).child(div().h(px(34.)).child(s.query.clone()))
            .child(super::locale::tr("Up to eight saved UTF-8 files, 4 KiB each. Enter one project-relative path per line."))
            .child(div().h(px(110.)).child(s.files.clone()));
        if !s.busy {
            panel = panel.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("Review local search")
                            .on_click(cx.listener(|w, _, _, cx| w.review_search(cx))),
                    )
                    .child(button("Clear search").on_click(cx.listener(|w, _, _, cx| {
                        if !w.semantic.busy
                            && ![&w.semantic.files, &w.semantic.model, &w.semantic.query]
                                .iter()
                                .any(|f| f.read(cx).is_composing())
                        {
                            w.semantic = Semantic::new(cx);
                            cx.notify();
                        }
                    }))),
            );
        }
        if let Some(review) = &s.reviewed
            && s.matches(&self.root, review, cx)
        {
            for (index, hit) in s.results.iter().enumerate() {
                let path = hit.path.clone();
                panel = panel.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("Open result").id(("semantic-hit", index)).on_click(
                            cx.listener(move |w, _, window, cx| {
                                w.show_tool(Pane::Files, cx);
                                if w.pane == Pane::Files {
                                    w.open_file(path.clone(), window, cx);
                                }
                            }),
                        ))
                        .child(format!("{:.3} · {}", hit.score, hit.path.display())),
                );
            }
            if s.results.is_empty() {
                panel = panel.child(format!(
                    "Model · {}     Query · {}",
                    review.model, review.query
                ));
                for (p, body) in &review.excerpts {
                    panel = panel
                        .child(div().text_color(rgb(MINT)).child(p.display().to_string()))
                        .child(div().child(body.clone()));
                }
                panel = panel.child(
                    button("Send to local Ollama")
                        .on_click(cx.listener(|w, _, _, cx| w.confirm_search(cx))),
                );
            }
        }
        panel
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn semantic_selection_is_bounded_and_relative() {
    let root = Path::new("project");
    for bad in [
        "",
        "../secret",
        "./test",
        "/foo",
        "a\na",
        "a\nb\nc\nd\ne\nf\ng\nh\ni",
    ] {
        assert!(paths(root, bad).is_err());
    }
    assert_eq!(
        paths(root, "src/한글.rs\nREADME.md").unwrap(),
        vec![root.join("src/한글.rs"), root.join("README.md")]
    );
}
