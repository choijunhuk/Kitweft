use super::{MINT, MUTED, button, input::TextInput, locale::tr};
use gpui::{prelude::*, *};
use kitweft_core::adapters::{ClaudeLimit, ClaudeStatus};
use kitweft_core::mission::{self, Difficulty, Engine};
use kitweft_core::usage::{
    Activity, Ledger, Priority, Recommendation, SOURCES, Source, Totals, matching_provider,
    project_id, recommend_checked, remaining,
};
use std::{io, path::PathBuf};

fn provider(source: Source) -> &'static str {
    match source {
        Source::Codex => "Codex",
        Source::Claude => "Claude Code",
        Source::Gemini => "Gemini",
        Source::OpenCode => "OpenCode",
        Source::Aider => "Aider",
        Source::Antigravity => "Antigravity",
        Source::Ollama => "Ollama",
    }
}

#[derive(Debug)]
enum Summary {
    Period(bool),
    Quota(kitweft_core::codex::QuotaSnapshot),
    Claude(ClaudeLimit, i64),
    Total(Option<Source>, Totals),
    Estimate(Totals),
    Remaining(Option<u64>, bool),
    Label(&'static str),
    Detail(&'static str, String),
    Filter(Option<Difficulty>, String, usize),
    Suggestion(Recommendation),
    Model(String, Source, String),
}

impl Summary {
    fn text(&self) -> String {
        match self {
            Self::Claude(limit, now) => {
                let state = match limit.status {
                    ClaudeStatus::Allowed => tr("Request allowed"),
                    ClaudeStatus::Warning => tr("Limit warning"),
                    ClaudeStatus::Rejected => {
                        tr("Limit rejected · temporarily excluded from suggestions")
                    }
                };
                let mut text = format!(
                    "Claude Code · {} · {state}",
                    tr("Latest completed request at refresh")
                );
                if let Some(left) = limit.remaining_percent {
                    text.push_str(&format!(" · ≈{left}% {}", tr("left")));
                }
                if let Some(reset) = limit.resets_at {
                    let minutes = (reset.saturating_sub(*now).max(0) as u64).div_ceil(60);
                    text.push_str(&format!(
                        " · {} {}h {}m",
                        tr("resets in"),
                        minutes / 60,
                        minutes % 60
                    ));
                }
                text
            }
            Self::Quota(quota) => format!(
                "{} · {}",
                tr("Codex account at refresh"),
                quota.format_with(tr)
            ),
            Self::Period(month) => if *month {
                tr("Month · UTC")
            } else {
                tr("Today · UTC")
            }
            .into(),
            Self::Total(source, row) => {
                let label = source.map_or_else(|| tr("All workspaces"), provider);
                let tokens = if row.requests == row.missing_tokens {
                    "—".into()
                } else if row.missing_tokens > 0 {
                    format!("≥ {}", row.tokens)
                } else {
                    row.tokens.to_string()
                };
                let cost = if row.requests == row.missing_cost && row.micros == 0 {
                    "—".into()
                } else if row.missing_cost > 0 {
                    format!("≥ ${:.6}", row.micros as f64 / 1e6)
                } else {
                    format!("${}.{:06}", row.micros / 1_000_000, row.micros % 1_000_000)
                };
                let mut line = format!(
                    "{label} · {} {} · {} {tokens} · {cost}",
                    tr("Requests"),
                    row.requests,
                    tr("Tokens")
                );
                if row.missing_cost > 0 {
                    line.push_str(&format!(
                        " · {} {}",
                        tr("Requests with incomplete cost"),
                        row.missing_cost
                    ));
                }
                if row.missing_tokens > 0 {
                    line.push_str(&format!(
                        " · {} {}",
                        tr("Requests without token counts"),
                        row.missing_tokens
                    ));
                }
                line
            }
            Self::Estimate(row) => {
                let Some(cost) = row.estimate_micros() else {
                    return tr("No estimate · incomplete cost history").into();
                };
                let amount = if cost == 0 && row.micros > 0 {
                    "< $0.000001".to_owned()
                } else {
                    format!("≈ ${}.{:06}", cost / 1_000_000, cost % 1_000_000)
                };
                format!(
                    "{} {amount} · {} {}",
                    tr("Estimated per request · project average this month"),
                    tr("Requests"),
                    row.requests
                )
            }
            Self::Remaining(None, _) => tr("Recorded-spend limit disabled").into(),
            Self::Remaining(Some(value), incomplete) => {
                let caveat = if *incomplete {
                    tr("Incomplete cost data")
                } else {
                    tr("Excludes unrecorded and in-flight charges")
                };
                format!(
                    "{} ≈ ${:.6} · {caveat}",
                    tr("Remaining based on recorded spend"),
                    *value as f64 / 1e6
                )
            }
            Self::Label(key) => tr(key).into(),
            Self::Detail(key, value) => format!("{} · {value}", tr(key)),
            Self::Filter(difficulty, query, count) => {
                let level = tr(difficulty.map_or("Any difficulty", Difficulty::label));
                let terms = if query.is_empty() {
                    tr("Any expertise")
                } else {
                    query
                };
                format!(
                    "{} · {level} · {terms} · {} {count}",
                    tr("Role filter at refresh"),
                    tr("Matching profiles")
                )
            }
            Self::Suggestion(choice) => match choice {
                Recommendation::Source(source) => format!(
                    "{} · {} · {}",
                    tr("Suggested from recent local records"),
                    provider(*source),
                    tr("Provider quota unverified · check permission before using")
                ),
                Recommendation::BudgetReached => {
                    tr("Recorded spending cap reached · no provider suggested").into()
                }
                Recommendation::BudgetInsufficient => {
                    tr("A typical request may exceed the remaining budget · choose manually").into()
                }
                Recommendation::CostIncomplete => {
                    tr("Cost records incomplete under active cap · choose manually").into()
                }
                Recommendation::EvidenceStale => {
                    tr("Provider history older than 14 days · choose manually").into()
                }
                Recommendation::NoEvidence => {
                    tr("No qualifying local evidence for this priority · choose manually").into()
                }
            },
            Self::Model(name, source, model) => {
                let model = if model.is_empty() {
                    tr("Provider default")
                } else {
                    model
                };
                format!(
                    "{name} · {} · {model} · {}",
                    provider(*source),
                    tr("Provider-level history only")
                )
            }
        }
    }
}

// Do not probe remote models while choosing a destination.
pub(super) fn alternative(
    root: &std::path::Path,
    current: Engine,
    codex_exhausted: bool,
    claude: &kitweft_core::adapters::ClaudeQuota,
) -> Result<Engine, String> {
    let view = Ledger::local()
        .and_then(|db| db.overview(project_id(root)))
        .map_err(|e| e.to_string())?;
    let rejected = claude
        .snapshot(view.now)
        .is_some_and(|q| q.status == ClaudeStatus::Rejected);
    let engine = |source| match source {
        Source::Codex => Engine::Codex,
        Source::Claude => Engine::Claude,
        Source::Gemini => Engine::Gemini,
        Source::Aider => Engine::Aider,
        Source::Antigravity => Engine::Antigravity,
        Source::Ollama => Engine::Ollama,
        Source::OpenCode => Engine::OpenCode,
    };
    let rows = view
        .providers
        .into_iter()
        .filter(|entry| {
            let candidate = engine(entry.source);
            entry.totals[1].requests > 0
                && candidate != current
                && !(candidate == Engine::Codex && codex_exhausted)
                && !(candidate == Engine::Claude && rejected)
                && candidate.available(root)
        })
        .map(|p| (p.source, p.totals[1], p.latest_this_month))
        .collect::<Vec<_>>();
    let choice = recommend_checked(
        &rows,
        Priority::Familiar,
        &remaining(view.limits.0, &view.all[0]),
        &remaining(view.limits.1, &view.all[1]),
        view.now,
    );
    match choice {
        Recommendation::Source(source) => Ok(engine(source)),
        other => Err(Summary::Suggestion(other).text()),
    }
}

pub struct Usage {
    claude_quota: kitweft_core::adapters::ClaudeQuota,
    pub(super) codex: Option<WeakEntity<super::agent::Agent>>,
    project: i64,
    root: PathBuf,
    expertise: Entity<TextInput>,
    difficulty: Option<Difficulty>,
    daily: Entity<TextInput>,
    monthly: Entity<TextInput>,
    summary: Vec<Summary>,
    activity: Vec<Activity>,
    filter: Option<Source>,
    note: Summary,
    loaded: bool,
    priority: Priority,
}

fn micros(value: &str) -> io::Result<i64> {
    let amount = value.trim().parse::<f64>().unwrap_or(f64::NAN);
    if !amount.is_finite()
        || !(0.0..=100000000.).contains(&amount)
        || (amount > 0. && amount < 0.000001)
    {
        return Err(io::Error::other(tr(
            "Enter 0 to disable a limit, or a positive dollar amount.",
        )));
    }
    Ok((amount * 1e6).round() as i64)
}
fn should_fill(loaded: bool, save: bool, value: &str) -> bool {
    save || (!loaded && value.is_empty())
}

impl Usage {
    pub fn new(
        root: PathBuf,
        claude_quota: kitweft_core::adapters::ClaudeQuota,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            claude_quota,
            codex: None,
            project: project_id(&root),
            root,
            expertise: cx.new(|cx| TextInput::new(cx, "Role expertise")),
            difficulty: None,
            daily: cx.new(|cx| TextInput::new(cx, "Daily")),
            monthly: cx.new(|cx| TextInput::new(cx, "Monthly")),
            summary: vec![],
            activity: vec![],
            filter: None,
            note: Summary::Label("Reported by providers on this device"),
            loaded: false,
            priority: Priority::Familiar,
        }
    }
    pub fn load(&mut self, save: bool, cx: &mut Context<Self>) {
        self.activity.clear();
        self.summary.clear();
        let mut saved = false;
        let mut op = || -> io::Result<()> {
            let db = Ledger::local()?;
            if save {
                if self.daily.read(cx).is_composing() || self.monthly.read(cx).is_composing() {
                    return Err(io::Error::other(tr("Finish typing first")));
                }
                db.set_limits(
                    micros(self.daily.read(cx).value())?,
                    micros(self.monthly.read(cx).value())?,
                )?;
                saved = true;
            }
            let view = db.overview(self.project)?;
            let (day, month) = view.limits;
            let daily_budget = remaining(day, &view.all[0]);
            let monthly_budget = remaining(month, &view.all[1]);
            let mut lines = vec![];
            for (period, budget) in [&daily_budget, &monthly_budget].into_iter().enumerate() {
                lines.push(Summary::Period(period == 1));
                for entry in &view.providers {
                    lines.push(Summary::Total(Some(entry.source), entry.totals[period]));
                }
                lines.push(Summary::Total(None, view.all[period]));
                lines.push(Summary::Remaining(budget.recorded, budget.incomplete));
            }
            let mut exhausted = false;
            if let Some(quota) = self
                .codex
                .as_ref()
                .and_then(|agent| agent.upgrade())
                .and_then(|agent| agent.read(cx).quota())
            {
                exhausted = quota.reached();
                lines.push(Summary::Quota(quota));
                if exhausted {
                    lines.push(Summary::Label("Codex limit reached · excluded from suggestions until reset or a new reading"));
                }
            }
            let now = view.now;
            let claude = self.claude_quota.snapshot(now);
            if let Some(limit) = claude {
                lines.push(Summary::Claude(limit, now));
            }
            let rejected = claude.is_some_and(|q| q.status == ClaudeStatus::Rejected);
            let mut rows = view
                .providers
                .into_iter()
                .filter(|entry| !exhausted || entry.source != Source::Codex)
                .filter(|entry| !rejected || entry.source != Source::Claude)
                .map(|entry| (entry.source, entry.totals[1], entry.latest_this_month))
                .collect::<Vec<_>>();
            let query = self.expertise.read(cx).value().trim();
            let filtered = self.difficulty.is_some()
                || !query.is_empty()
                || self.expertise.read(cx).is_composing();
            let mut candidates = Vec::new();
            let mut available = true;
            if filtered {
                if self.expertise.read(cx).is_composing() || query.len() > 256 {
                    lines.push(Summary::Label(
                        "Finish typing or shorten the expertise filter to 256 bytes.",
                    ));
                    available = false;
                } else {
                    match mission::profile_folder()
                        .and_then(|dir| mission::project_profiles(&dir, &self.root))
                    {
                        Ok((profiles, skipped)) => {
                            if skipped > 0 {
                                lines.push(Summary::Detail(
                                    "Skipped invalid role profiles",
                                    skipped.to_string(),
                                ));
                            }
                            for profile in profiles {
                                if let Some(source) =
                                    matching_provider(&profile, self.difficulty, query)
                                {
                                    candidates.push((source, profile));
                                }
                            }
                            rows.retain(|(source, _, _)| {
                                candidates.iter().any(|(s, _)| s == source)
                            });
                            lines.push(Summary::Filter(
                                self.difficulty,
                                query.to_owned(),
                                candidates.len(),
                            ));
                            if candidates.is_empty() {
                                available = false;
                                lines.push(Summary::Label("No saved role matches. Edit a role in Mission or clear the filters."));
                            }
                        }
                        Err(e) => {
                            available = false;
                            lines.push(Summary::Detail("Role lookup unavailable", e.to_string()));
                        }
                    }
                }
            }
            if available {
                let recommendation =
                    recommend_checked(&rows, self.priority, &daily_budget, &monthly_budget, now);
                lines.push(Summary::Suggestion(recommendation));
                if let Recommendation::Source(chosen) = recommendation {
                    if let Some((_, total, _)) =
                        rows.iter().find(|(source, _, _)| *source == chosen)
                    {
                        lines.push(Summary::Estimate(*total));
                    }
                    for (_, profile) in candidates
                        .into_iter()
                        .filter(|(source, _)| *source == chosen)
                    {
                        lines.push(Summary::Model(profile.name, chosen, profile.model));
                    }
                }
            }
            self.activity = db.timeline(self.project, self.filter, 100)?;
            self.summary = lines;
            if should_fill(self.loaded, save, self.daily.read(cx).value()) {
                self.daily
                    .update(cx, |i, cx| i.set((day as f64 / 1e6).to_string(), cx));
            }
            if should_fill(self.loaded, save, self.monthly.read(cx).value()) {
                self.monthly
                    .update(cx, |i, cx| i.set((month as f64 / 1e6).to_string(), cx));
            }
            self.loaded = true;
            Ok(())
        };
        self.note = match op() {
            Ok(()) if save => Summary::Label("Recorded-spend limits saved"),
            Ok(()) => Summary::Label("Reported by providers on this device"),
            Err(e) if saved => Summary::Detail("Limits saved but refresh failed", e.to_string()),
            Err(e) => Summary::Detail("AI usage", e.to_string()),
        };
        cx.notify();
    }
}

impl Render for Usage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div()
            .id("usage-page")
            .size_full()
            .overflow_y_scroll()
            .p_5()
            .text_sm()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_lg().child(super::locale::tr("AI usage")))
                    .child(
                        button("Refresh").on_click(cx.listener(|s, _, _, cx| s.load(false, cx))),
                    ),
            )
            .child(div().text_color(rgb(MUTED)).my_2().child(self.note.text()));
        page = page.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(super::locale::tr("Role expertise"))
                .child(
                    div()
                        .w(px(200.))
                        .h(px(28.))
                        .bg(rgb(0x17232b))
                        .child(self.expertise.clone()),
                )
                .child(
                    button(self.difficulty.map_or("Any difficulty", Difficulty::label)).on_click(
                        cx.listener(|s, _, _, cx| {
                            s.difficulty = Difficulty::next(s.difficulty);
                            s.load(false, cx);
                        }),
                    ),
                )
                .child(
                    button("Suggest model").on_click(cx.listener(|s, _, _, cx| s.load(false, cx))),
                )
                .child(button("Clear filters").on_click(cx.listener(|s, _, _, cx| {
                    s.difficulty = None;
                    s.expertise.update(cx, |i, cx| i.set(String::new(), cx));
                    s.load(false, cx);
                }))),
        );
        page = page.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    button("Prefer familiar").on_click(cx.listener(|s, _, _, cx| {
                        s.priority = Priority::Familiar;
                        s.load(false, cx);
                    })),
                )
                .child(
                    button("Prefer recorded cost").on_click(cx.listener(|s, _, _, cx| {
                        s.priority = Priority::RecordedCost;
                        s.load(false, cx);
                    })),
                ),
        );
        for line in &self.summary {
            page = page.child(
                div()
                    .py_2()
                    .when(matches!(line, Summary::Period(_)), |d| {
                        d.text_color(rgb(MINT)).mt_2()
                    })
                    .when_some(
                        match line {
                            Summary::Total(Some(source), _) => {
                                super::provider_icon::icon(provider(*source))
                            }
                            Summary::Claude(..) => super::provider_icon::icon("Claude Code"),
                            Summary::Quota(..) => super::provider_icon::icon("Codex"),
                            _ => None,
                        },
                        |d, icon| d.flex().items_center().gap_2().child(icon),
                    )
                    .child(line.text()),
            );
        }
        page=page.child(div().mt_4().text_color(rgb(MINT)).child(super::locale::tr("Project activity · recorded local events")))
            .child(div().text_color(rgb(MUTED)).child(super::locale::tr("Event IDs remain stable in this database. UTC seconds, source and outcome are shown without prompts.")))
            .child(div().flex().gap_2().child(button("All activity").on_click(cx.listener(|s,_,_,cx|{s.filter=None;s.load(false,cx);})))) ;
        for source in SOURCES {
            page = page.child(
                button(provider(source)).on_click(cx.listener(move |s, _, _, cx| {
                    s.filter = Some(source);
                    s.load(false, cx);
                })),
            )
        }
        for event in &self.activity {
            page = page.child(div().py_1().child(format!(
                "{}{} · {} · {} UTC · {}",
                if event.imported {
                    super::locale::tr("Imported · ")
                } else {
                    ""
                },
                event.id,
                event.source,
                event.stamp,
                event.summary
            )));
        }
        page.child(div().mt_4().text_color(rgb(MINT)).child(super::locale::tr("Limits across all workspaces · USD")))
            .child(div().my_2().child(super::locale::tr("Checks recorded estimates before new requests. Missing prices and in-flight charges are not included. Zero disables a limit.")))
            .child(div().flex().gap_2().items_center().child(super::locale::tr("Daily")).child(div().w(px(155.)).h(px(28.)).bg(rgb(0x17232b)).child(self.daily.clone()))
            .child(super::locale::tr("Monthly")).child(div().w(px(155.)).h(px(28.)).bg(rgb(0x17232b)).child(self.monthly.clone()))
            .child(button("Save limits").on_click(cx.listener(|s,_,_,cx|s.load(true,cx)))))
    }
}
#[cfg(all(test, feature = "window-test"))]
#[allow(dead_code)]
impl Usage {
    #[cfg(unix)]
    pub(super) fn fixture_quota(&self, request: &str) {
        let observed = self.summary.iter().find_map(|line| match line {
            Summary::Claude(q, _) => Some((q.status, line.text())),
            _ => None,
        });
        let suggested = self.summary.iter().any(|s| {
            matches!(
                s,
                Summary::Suggestion(Recommendation::Source(Source::Claude))
            )
        });
        match request {
            "reject" => {
                assert_eq!(observed.unwrap().0, ClaudeStatus::Rejected);
                assert!(!suggested);
            }
            "warn" => {
                let (state, text) = observed.unwrap();
                assert_eq!(state, ClaudeStatus::Warning);
                assert!(text.contains("15%") && suggested, "{text}");
            }
            _ => assert!(observed.is_none() && suggested),
        }
    }
    pub(super) fn fixture_budget_label(&self) -> String {
        let line = self
            .summary
            .iter()
            .find(|row| matches!(row, Summary::Total(Some(Source::Gemini), _)))
            .unwrap()
            .text();
        assert!(
            line.contains("Gemini") && line.contains("$0.2000") && line.contains("8"),
            "{line}"
        );
        self.summary
            .iter()
            .find(|row| matches!(row, Summary::Suggestion(Recommendation::BudgetReached)))
            .unwrap()
            .text()
    }
    pub(super) fn fixture_role_filter(&mut self, cx: &mut Context<Self>) {
        use mission::{Engine, Mission};
        let dir = mission::profile_folder().unwrap();
        let ledger = Ledger::local().unwrap();
        let mut mission = Mission::new(&self.root, "fixture").unwrap();
        for (engine, source, model, expertise, cost) in [
            (Engine::Claude, Source::Claude, "mock-ui", "Design", 0.01),
            (
                Engine::Gemini,
                Source::Gemini,
                "mock-rust",
                "Rust review",
                0.2,
            ),
        ] {
            let idx = mission.tasks.len();
            mission.add(model, "fixture", engine, vec![]).unwrap();
            let profile = &mut mission.tasks[idx].profile;
            profile.expertise = expertise.into();
            profile.model = model.into();
            profile.difficulty = Some(Difficulty::Complex);
            mission::save_profile(&dir, profile).unwrap();
            ledger
                .record(self.project, source, Some(8), Some(cost))
                .unwrap();
        }
        self.priority = Priority::RecordedCost;
        self.difficulty = Some(Difficulty::Complex);
        self.expertise.update(cx, |i, cx| i.set("rust".into(), cx));
        self.load(false, cx);
        assert!(
            self.summary.iter().any(|s| s.text().contains("mock-rust")),
            "{:?} {}",
            self.summary,
            self.note.text()
        );
        assert!(!self.summary.iter().any(|s| s.text().contains("mock-ui")));
        ledger.set_limits(100_000, 0).unwrap();
        self.load(false, cx);
        assert!(
            self.summary
                .iter()
                .any(|s| matches!(s, Summary::Suggestion(Recommendation::BudgetReached)))
        );
        assert!(!self.summary.iter().any(|s| s.text().contains("mock-rust")));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn estimates_distinguish_sub_micro_costs_from_free_and_unknown() {
        use super::*;
        let mut row = Totals {
            requests: 2,
            micros: 1,
            ..Default::default()
        };
        assert!(Summary::Estimate(row).text().contains("< $0.000001"));
        assert!(
            Summary::Total(Some(Source::Claude), row)
                .text()
                .contains("$0.000001")
        );
        row.micros = 0;
        assert!(Summary::Estimate(row).text().contains("≈ $0.000000"));
        row.missing_cost = 1;
        assert!(!Summary::Estimate(row).text().contains('$'));
    }

    #[test]
    fn usage_distinguishes_missing_counts_and_preserves_raw_values() {
        use super::*;
        let mixed = Summary::Total(
            Some(Source::Claude),
            Totals {
                requests: 3,
                tokens: 17,
                missing_tokens: 1,
                micros: 12345,
                missing_cost: 2,
            },
        );
        let line = mixed.text();
        for item in [
            "Claude Code",
            "≥ 17",
            "≥ $0.012345",
            tr("Requests with incomplete cost"),
            tr("Requests without token counts"),
        ] {
            assert!(line.contains(item), "{line}");
        }
        assert_eq!(
            Summary::Model("Daily".into(), Source::Gemini, "Replace".into()).text(),
            format!(
                "Daily · Gemini · Replace · {}",
                tr("Provider-level history only")
            )
        );
    }
    #[test]
    fn native_scenarios_have_unique_switches() {
        let src = include_str!("../tests/window.rs");
        let mut names = std::collections::HashSet::new();
        for tail in src.split("var_os(\"KITWEFT_TEST_").skip(1) {
            let key = tail.split('"').next().unwrap();
            if key.ends_with("_ONLY") {
                assert!(names.insert(key), "shadowed test switch {key}");
            }
        }
        assert!(names.len() > 10);
    }
    #[test]
    fn invalid_limits_never_disable_the_budget() {
        assert!(!super::should_fill(false, false, "2.5"));
        assert!(super::should_fill(false, false, ""));
        assert!(super::should_fill(true, true, "2.5"));
        for raw in ["", "NaN", "0.00000001", "-1", "inf"] {
            assert!(super::micros(raw).is_err())
        }
        assert_eq!(super::micros("2.50").unwrap(), 2500000);
        assert_eq!(super::micros("0").unwrap(), 0);
    }
}
