//! Local usage ledger. Persist numbers only, never prompts, commands or credentials.
use std::{
    ffi::{CString, c_char, c_void},
    fs, io,
    path::Path,
    ptr,
};

#[cfg_attr(windows, link(name = "winsqlite3"))]
#[cfg_attr(not(windows), link(name = "sqlite3"))]
unsafe extern "C" {
    fn sqlite3_open_v2(
        name: *const c_char,
        out: *mut *mut c_void,
        flags: i32,
        vfs: *const c_char,
    ) -> i32;
    fn sqlite3_close_v2(db: *mut c_void) -> i32;
    fn sqlite3_busy_timeout(db: *mut c_void, ms: i32) -> i32;
    fn sqlite3_prepare_v2(
        db: *mut c_void,
        sql: *const c_char,
        n: i32,
        stmt: *mut *mut c_void,
        tail: *mut *const c_char,
    ) -> i32;
    fn sqlite3_bind_int64(stmt: *mut c_void, index: i32, value: i64) -> i32;
    fn sqlite3_step(stmt: *mut c_void) -> i32;
    fn sqlite3_column_int64(stmt: *mut c_void, index: i32) -> i64;
    fn sqlite3_column_count(stmt: *mut c_void) -> i32;
    fn sqlite3_finalize(stmt: *mut c_void) -> i32;
}

struct Statement(*mut c_void);
impl Drop for Statement {
    fn drop(&mut self) {
        // SAFETY: only constructed from successful prepare and not copied.
        unsafe {
            sqlite3_finalize(self.0);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum Decision {
    Declined = 0,
    AcceptedOnce = 1,
    PolicyDenied = 2,
    Interrupted = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum RequestKind {
    Command = 1,
    FileChange = 2,
    Other = 3,
}

pub struct Ledger(*mut c_void);
impl Drop for Ledger {
    fn drop(&mut self) {
        // SAFETY: open_v2 created this connection and all statements are local to query.
        unsafe {
            sqlite3_close_v2(self.0);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum Source {
    Codex = 1,
    Claude = 2,
    Gemini = 3,
    OpenCode = 4,
    Aider = 5,
    Ollama = 6,
    Antigravity = 7,
}
#[derive(Clone, Debug)]
pub struct Activity {
    pub id: String,
    pub stamp: i64,
    pub source: &'static str,
    pub summary: String,
    pub imported: bool,
    order: i64,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct Totals {
    pub requests: u64,
    pub tokens: u64,
    pub missing_tokens: u64,
    pub micros: u64,
    pub missing_cost: u64,
}

impl Totals {
    /// Historical mean, rounded down to whole millionths of a dollar for budget checks.
    pub fn estimate_micros(&self) -> Option<u64> {
        if self.missing_cost != 0 {
            return None;
        }
        self.micros.checked_div(self.requests)
    }
}

pub struct Overview {
    pub limits: (i64, i64),
    pub now: i64,
    pub all: [Totals; 2],
    pub providers: Vec<ProviderUsage>,
}
pub struct ProviderUsage {
    pub source: Source,
    pub totals: [Totals; 2],
    pub latest_this_month: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Familiar,
    RecordedCost,
}

pub const SOURCES: [Source; 7] = [
    Source::Codex,
    Source::Claude,
    Source::Gemini,
    Source::OpenCode,
    Source::Aider,
    Source::Ollama,
    Source::Antigravity,
];

/// A role is eligible only for the difficulty and expertise the user assigned.
/// The ledger measures providers, so this never ranks models within a provider.
pub fn matching_provider(
    profile: &crate::mission::RoleProfile,
    difficulty: Option<crate::mission::Difficulty>,
    expertise: &str,
) -> Option<Source> {
    if difficulty.is_some() && difficulty != profile.difficulty {
        return None;
    }
    let keywords = expertise.trim().to_lowercase();
    let skills = profile.expertise.to_lowercase();
    let delimiter = |c: char| c.is_whitespace() || ",;/|()[]、，·".contains(c);
    let terms = keywords
        .split(delimiter)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    if (!keywords.is_empty() && terms.is_empty())
        || !terms
            .iter()
            .all(|word| skills.split(delimiter).any(|skill| skill == *word))
    {
        return None;
    }
    if !cfg!(unix) && profile.engine == crate::mission::Engine::Aider {
        return None;
    }
    Some(
        profile
            .engine
            .provider()
            .map_or(Source::Codex, crate::adapters::source),
    )
}

pub fn recommend(rows: &[(Source, Totals)], priority: Priority) -> Option<Source> {
    rows.iter()
        .filter(|(_, t)| t.requests > 0)
        .filter(|(_, t)| priority != Priority::RecordedCost || t.missing_cost == 0)
        .min_by_key(|(_, t)| match priority {
            Priority::Familiar => u128::MAX - t.requests as u128,
            Priority::RecordedCost => (t.micros as u128 * 1_000_000) / t.requests as u128,
        })
        .map(|(source, _)| *source)
}

pub struct Remaining {
    pub recorded: Option<u64>,
    pub incomplete: bool,
}

pub fn remaining(limit: i64, total: &Totals) -> Remaining {
    Remaining {
        recorded: (limit > 0).then(|| (limit as u64).saturating_sub(total.micros)),
        incomplete: total.missing_cost > 0,
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Recommendation {
    Source(Source),
    BudgetReached,
    BudgetInsufficient,
    CostIncomplete,
    EvidenceStale,
    NoEvidence,
}
/// Uses recorded spend and local history only. Provider-side quotas are unknown.
pub fn recommend_checked(
    rows: &[(Source, Totals, Option<i64>)],
    priority: Priority,
    daily: &Remaining,
    monthly: &Remaining,
    now: i64,
) -> Recommendation {
    if [daily, monthly]
        .iter()
        .any(|budget| budget.recorded == Some(0))
    {
        return Recommendation::BudgetReached;
    }
    if [daily, monthly]
        .iter()
        .any(|budget| budget.recorded.is_some() && budget.incomplete)
    {
        return Recommendation::CostIncomplete;
    }
    let seen = rows.iter().any(|(_, total, _)| total.requests > 0);
    let eligible = rows
        .iter()
        .filter(|(_, total, latest)| {
            total.requests > 0
                && latest
                    .is_some_and(|stamp| stamp <= now && now.saturating_sub(stamp) <= 14 * 86_400)
        })
        .filter(|(_, total, _)| {
            let estimate = total.estimate_micros();
            [daily, monthly].iter().all(|budget| {
                budget
                    .recorded
                    .is_none_or(|left| estimate.is_some_and(|cost| cost < left))
            })
        })
        .map(|(source, total, _)| (*source, *total))
        .collect::<Vec<_>>();
    if let Some(source) = recommend(&eligible, priority) {
        Recommendation::Source(source)
    } else if (daily.recorded.is_some() || monthly.recorded.is_some())
        && rows.iter().any(|(_, total, latest)| {
            total.missing_cost > 0
                && latest
                    .is_some_and(|stamp| stamp <= now && now.saturating_sub(stamp) <= 14 * 86_400)
        })
    {
        Recommendation::CostIncomplete
    } else if seen
        && (daily.recorded.is_some() || monthly.recorded.is_some())
        && rows.iter().any(|(_, total, latest)| {
            total.requests > 0
                && latest
                    .is_some_and(|stamp| stamp <= now && now.saturating_sub(stamp) <= 14 * 86_400)
        })
    {
        Recommendation::BudgetInsufficient
    } else if seen
        && rows.iter().all(|(_, total, latest)| {
            total.requests == 0
                || latest.is_none_or(|stamp| stamp > now || now.saturating_sub(stamp) > 14 * 86_400)
        })
    {
        Recommendation::EvidenceStale
    } else {
        Recommendation::NoEvidence
    }
}

fn check(code: i32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!("Usage database error {code}")))
    }
}
pub fn project_id(root: &Path) -> i64 {
    let canonical = root.canonicalize();
    path_id(canonical.as_deref().unwrap_or(root))
}
pub(crate) fn path_id(root: &Path) -> i64 {
    root.as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf29ce484222325_u64, |v, b| {
            (v ^ *b as u64).wrapping_mul(0x100000001b3)
        }) as i64
}
const USAGE_COLUMNS: &str = "(id INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL, source INTEGER NOT NULL, stamp TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, tokens INTEGER, cost INTEGER, run_id INTEGER)";
impl Ledger {
    pub fn local() -> io::Result<Self> {
        Self::open(&Self::local_path()?)
    }

    pub(crate) fn local_path() -> io::Result<std::path::PathBuf> {
        let dir = Self::settings_dir()?;
        fs::create_dir_all(&dir)?;
        Ok(dir.join("usage.sqlite"))
    }

    pub fn settings_dir() -> io::Result<std::path::PathBuf> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(|| io::Error::other("No user directory"))?;
        Self::path_in_home(Path::new(&home))
    }

    fn path_in_home(home: &Path) -> io::Result<std::path::PathBuf> {
        // Resolve only the home alias. SQLite must still reject links below it.
        #[cfg(unix)]
        let home = home.canonicalize()?;
        let dir = home.join(".kitweft");
        if dir.is_symlink() {
            return Err(io::Error::other("Usage directory cannot be a link"));
        }
        Ok(dir)
    }

    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let db = Self::open_database(path)?;
        db.query("CREATE TABLE IF NOT EXISTS history_lineage(project INTEGER NOT NULL, local_row INTEGER NOT NULL, kind INTEGER NOT NULL, origin INTEGER NOT NULL, source_row INTEGER NOT NULL, PRIMARY KEY(project,local_row,kind))",&[])?;
        db.query("CREATE INDEX IF NOT EXISTS history_by_source ON history_lineage(project,origin,source_row,kind)",&[])?;
        db.query(
            &format!("CREATE TABLE IF NOT EXISTS usage{USAGE_COLUMNS}"),
            &[],
        )?;
        db.query(
            "CREATE INDEX IF NOT EXISTS usage_time ON usage(stamp,project)",
            &[],
        )?;
        db.query("CREATE TABLE IF NOT EXISTS budgets (id INTEGER PRIMARY KEY, daily INTEGER NOT NULL, monthly INTEGER NOT NULL)",&[])?;
        db.query("CREATE TABLE IF NOT EXISTS decisions (id INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL, stamp INTEGER NOT NULL DEFAULT (CAST(strftime('%s','now') AS INTEGER)), kind INTEGER NOT NULL, decision INTEGER NOT NULL, queued INTEGER NOT NULL)",&[])?;
        db.query(
            "CREATE INDEX IF NOT EXISTS decisions_by_project ON decisions(project,id)",
            &[],
        )?;
        db.query("CREATE TABLE IF NOT EXISTS flow_events(id INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL, stamp INTEGER NOT NULL DEFAULT (CAST(strftime('%s','now') AS INTEGER)), flow INTEGER, step INTEGER NOT NULL, attempt INTEGER NOT NULL, event INTEGER NOT NULL, code INTEGER, recovered INTEGER DEFAULT 0)",&[])?;
        db.query(
            "CREATE INDEX IF NOT EXISTS flow_by_project ON flow_events(project,id)",
            &[],
        )?;
        db.query("CREATE TABLE IF NOT EXISTS snapshot_tests (id INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL, stamp INTEGER NOT NULL DEFAULT (CAST(strftime('%s','now') AS INTEGER)), outcome INTEGER NOT NULL, width INTEGER NOT NULL, a INTEGER, b INTEGER, c INTEGER, d INTEGER)", &[])?;
        db.query(
            "CREATE INDEX IF NOT EXISTS tests_by_project ON snapshot_tests(project,id)",
            &[],
        )?;
        if db.query(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='codex_runs'",
            &[],
        )? == [1]
        {
            db.query("ALTER TABLE codex_runs RENAME TO agent_runs", &[])?;
        }
        db.query("CREATE TABLE IF NOT EXISTS agent_runs (id INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER NOT NULL, source INTEGER NOT NULL DEFAULT 1, stamp INTEGER NOT NULL DEFAULT (CAST(strftime('%s','now') AS INTEGER)), outcome INTEGER, has_diff INTEGER)", &[])?;
        db.query(
            "CREATE INDEX IF NOT EXISTS runs_by_project ON agent_runs(project,id)",
            &[],
        )?;
        if db.query(
            "SELECT count(*) FROM pragma_table_info('agent_runs') WHERE name='source'",
            &[],
        )? == [0]
        {
            db.query(
                "ALTER TABLE agent_runs ADD COLUMN source INTEGER NOT NULL DEFAULT 1",
                &[],
            )?;
        }
        for table in ["usage", "decisions"] {
            let check =
                format!("SELECT count(*) FROM pragma_table_info('{table}') WHERE name='run_id'");
            if db.query(&check, &[])? == [0]
                && let Err(err) = db.query(
                    &format!("ALTER TABLE {table} ADD COLUMN run_id INTEGER"),
                    &[],
                )
                && db.query(&check, &[])? != [1]
            {
                return Err(err);
            }
        }
        db.pin_usage_ids()?;
        const PARTIAL: &str =
            "SELECT count(*) FROM pragma_table_info('usage') WHERE name='cost_partial'";
        if db.query(PARTIAL,&[])?==[0]
            && let Err(error)=db.query("ALTER TABLE usage ADD COLUMN cost_partial INTEGER NOT NULL DEFAULT 0 CHECK(cost_partial IN (0,1) AND (cost_partial=0 OR cost IS NOT NULL))",&[])
            && db.query(PARTIAL,&[])?!=[1] {
            return Err(error);
        }
        Ok(db)
    }

    // Preserve old archive identities even if SQLite later rebuilds the database.
    fn pin_usage_ids(&self) -> io::Result<()> {
        const PINNED: &str = "SELECT count(*) FROM pragma_table_info('usage') WHERE name='id' AND type='INTEGER' AND pk=1";
        if self.query(PINNED, &[])? == [1] {
            return Ok(());
        }
        self.query("BEGIN IMMEDIATE", &[])?;
        let result = (|| {
            if self.query(PINNED, &[])? == [1] {
                return Ok(());
            }
            if self.query("SELECT count(*),sum(name IN ('project','source','stamp','tokens','cost','run_id')) FROM pragma_table_xinfo('usage')",&[])?!=[6,6]
                || self.query("SELECT count(*) FROM sqlite_master WHERE tbl_name='usage' AND type IN ('trigger','index') AND name!='usage_time'",&[])?!=[0] {
                return Err(io::Error::other("Unrecognized usage schema. Migration cancelled."));
            }
            self.query(&format!("CREATE TABLE usage_with_ids{USAGE_COLUMNS}"), &[])?;
            self.query("INSERT INTO usage_with_ids(id,project,source,stamp,tokens,cost,run_id) SELECT rowid,project,source,stamp,tokens,cost,run_id FROM usage",&[])?;
            if self.query(
                "SELECT (SELECT count(*) FROM usage)=(SELECT count(*) FROM usage_with_ids)",
                &[],
            )? != [1]
            {
                return Err(io::Error::other("Usage migration row mismatch"));
            }
            self.query("DROP TABLE usage", &[])?;
            self.query("ALTER TABLE usage_with_ids RENAME TO usage", &[])?;
            self.query("CREATE INDEX usage_time ON usage(stamp,project)", &[])?;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = self.query("ROLLBACK", &[]);
            return Err(error);
        }
        self.query("COMMIT", &[])?;
        Ok(())
    }

    pub(crate) fn open_database(path: &Path) -> io::Result<Self> {
        if path.is_symlink() {
            return Err(io::Error::other("Usage database cannot be a link"));
        }
        let name = CString::new(
            path.to_str()
                .ok_or_else(|| io::Error::other("Expected UTF-8 path"))?,
        )?;
        let mut raw = ptr::null_mut();
        // SAFETY: C string is live through the call. READWRITE | CREATE | NOFOLLOW.
        let code =
            unsafe { sqlite3_open_v2(name.as_ptr(), &mut raw, 2 | 4 | 0x01000000, ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::other("Usage store unavailable"));
        }
        let db = Self(raw);
        check(code)?;
        // SAFETY: db holds the live connection.
        check(unsafe { sqlite3_busy_timeout(raw, 100) })?;
        db.query("PRAGMA trusted_schema=OFF", &[])?;
        Ok(db)
    }

    pub(crate) fn query(&self, sql: &str, params: &[i64]) -> io::Result<Vec<i64>> {
        Ok(self
            .query_all(sql, params)?
            .into_iter()
            .next()
            .unwrap_or_default())
    }

    pub(crate) fn query_all(&self, sql: &str, params: &[i64]) -> io::Result<Vec<Vec<i64>>> {
        let text = CString::new(sql)?;
        let mut stmt = ptr::null_mut();
        // SAFETY: statement borrows the connection only for this function, SQL is NUL-terminated.
        check(unsafe {
            sqlite3_prepare_v2(self.0, text.as_ptr(), -1, &mut stmt, ptr::null_mut())
        })?;
        if stmt.is_null() {
            return Err(io::Error::other("Missing statement"));
        }
        let stmt = Statement(stmt);
        for (i, value) in params.iter().enumerate() {
            // SAFETY: only integers are bound; no borrowed buffers cross the FFI boundary.
            check(unsafe { sqlite3_bind_int64(stmt.0, (i + 1) as i32, *value) })?;
        }
        // SAFETY: valid prepared statement, columns queried only on SQLITE_ROW and within reported bounds.
        unsafe {
            let mut rows = Vec::new();
            loop {
                match sqlite3_step(stmt.0) {
                    100 => rows.push(
                        (0..sqlite3_column_count(stmt.0))
                            .map(|i| sqlite3_column_int64(stmt.0, i))
                            .collect(),
                    ),
                    101 => return Ok(rows),
                    code => {
                        return Err(io::Error::other(format!("Database query failed ({code})")));
                    }
                }
            }
        }
    }

    pub(crate) fn start_codex(&self, project: i64) -> io::Result<i64> {
        self.start_run(project, Source::Codex)
    }

    pub(crate) fn start_run(&self, project: i64, source: Source) -> io::Result<i64> {
        self.query(
            "INSERT INTO agent_runs(project,source) VALUES(?1,?2)",
            &[project, source as i64],
        )?;
        Ok(self.query("SELECT last_insert_rowid()", &[])?[0])
    }

    pub(crate) fn finish_codex(
        &self,
        project: i64,
        run: i64,
        status: &str,
        diff: bool,
        tokens: Option<u64>,
    ) -> io::Result<()> {
        self.finish_run(
            project,
            run,
            Source::Codex,
            status,
            diff,
            (tokens, None, false),
        )
    }

    pub(crate) fn finish_run(
        &self,
        project: i64,
        run: i64,
        source: Source,
        status: &str,
        diff: bool,
        usage: (Option<u64>, Option<f64>, bool),
    ) -> io::Result<()> {
        let outcome = match status {
            "completed" => 1,
            "failed" => 2,
            "interrupted" => 3,
            "timeout" => 4,
            _ => 0,
        };
        self.query("BEGIN IMMEDIATE", &[])?;
        let result = (|| {
            self.query("UPDATE agent_runs SET outcome=?3,has_diff=?4,stamp=CAST(strftime('%s','now') AS INTEGER) WHERE project=?1 AND id=?2 AND outcome IS NULL AND source=?5", &[project,run,outcome,diff as i64,source as i64])?;
            if self.query("SELECT changes()", &[])? != [1] {
                return Err(io::Error::other("Missing or completed agent run"));
            }
            self.record_for_run(project, source, usage, Some(run))?;
            self.query("COMMIT", &[])?;
            Ok(())
        })();
        if result.is_err() {
            let _ = self.query("ROLLBACK", &[]);
        }
        result
    }

    // Only numeric categories cross the SQL boundary. A queued decision is not execution evidence.
    pub(crate) fn decision(
        &self,
        project: i64,
        kind: RequestKind,
        decision: Decision,
        queued: bool,
        run: Option<i64>,
    ) -> io::Result<()> {
        self.query(
            "INSERT INTO decisions(project,kind,decision,queued,run_id) VALUES(?1,?2,?3,?4,(SELECT id FROM agent_runs WHERE project=?1 AND id=?5 AND source=1 AND outcome IS NULL))",
            &[project, kind as i64, decision as i64, queued as i64, run.unwrap_or(0)],
        )?;
        Ok(())
    }

    fn test_key(project: i64, tree: &str, outcome: i64) -> io::Result<[i64; 7]> {
        if !matches!(tree.len(), 40 | 64) || !tree.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::Error::other("Invalid Git tree"));
        }
        // Keep the ledger integer-only and preserve leading zeroes in both Git hash formats.
        let mut args = [project, outcome, tree.len() as i64, 0, 0, 0, 0];
        for (chunk, slot) in tree.as_bytes().chunks(16).zip(&mut args[3..]) {
            *slot = u64::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap() as i64;
        }
        Ok(args)
    }
    pub(crate) fn local_test_for_tree(
        &self,
        project: i64,
        tree: &str,
        since: i64,
    ) -> io::Result<Option<i64>> {
        let key = Self::test_key(project, tree, 1)?;
        let mut args = key.to_vec();
        args.push(since);
        Ok(self.query("SELECT CASE WHEN outcome=?2 THEN id ELSE 0 END FROM snapshot_tests t WHERE project=?1 AND width=?3 AND a=?4 AND b=?5 AND c=?6 AND d=?7 AND stamp>=?8 AND NOT EXISTS(SELECT 1 FROM history_lineage l WHERE l.project=t.project AND l.kind=3 AND l.local_row=t.id) ORDER BY stamp DESC,id DESC LIMIT 1",&args)?.first().copied().filter(|id|*id>0))
    }

    pub fn record_test(
        &self,
        project: i64,
        tree: &str,
        exit: Option<i32>,
        timed_out: bool,
        verified: bool,
    ) -> io::Result<String> {
        let outcome = match (timed_out, exit, verified) {
            (true, _, _) => 3,
            (false, Some(0), true) => 1,
            (false, Some(0), false) => 2,
            _ => 0,
        };
        let args = Self::test_key(project, tree, outcome)?;
        self.query("INSERT INTO snapshot_tests(project,outcome,width,a,b,c,d) VALUES(?1,?2,?3,?4,?5,?6,?7)", &args)?;
        let id = self.query("SELECT last_insert_rowid()", &[])?;
        Ok(format!("test:{}", id[0]))
    }

    pub fn timeline(
        &self,
        project: i64,
        filter: Option<Source>,
        limit: usize,
    ) -> io::Result<Vec<Activity>> {
        let limit = limit.min(100);
        let mut events = Vec::new();
        let provider_name = |source: &i64| match source {
            1 => "Codex",
            2 => "Claude",
            3 => "Gemini",
            4 => "OpenCode",
            5 => "Aider",
            6 => "Ollama",
            7 => "Antigravity",
            _ => "Unknown provider",
        };
        let linked = |id: &i64| {
            if *id > 0 {
                format!("run:{id} · ")
            } else {
                String::new()
            }
        };
        for row in self.query_all("SELECT rowid,CAST(strftime('%s',stamp) AS INTEGER),source,COALESCE(tokens,-1),COALESCE(cost,-1),COALESCE(run_id,0),cost_partial,EXISTS(SELECT 1 FROM history_lineage l WHERE l.project=?1 AND l.kind=0 AND l.local_row=usage.rowid) FROM usage WHERE project=?1 AND (?2=0 OR source=?2) ORDER BY stamp DESC,rowid DESC LIMIT 100",&[project,filter.map_or(0,|s|s as i64)])? {
            let [id,stamp,source,tokens,cost,run,partial,imported]=row.as_slice() else {return Err(io::Error::other("Invalid usage event"));};
            let provider=provider_name(source);
            events.push(Activity{imported:*imported!=0,order:*id,id:format!("usage:{id}"),stamp:*stamp,source:provider,summary:format!("{}{} tokens · {}",linked(run),if *tokens<0 {"unknown".into()} else {tokens.to_string()},if *cost<0 {"cost unknown".into()} else if *partial!=0 {format!("at least ${:.6} recorded",*cost as f64 / 1e6)} else {format!("${:.6} recorded",*cost as f64 / 1e6)})});
        }
        for row in self.query_all("SELECT id,stamp,COALESCE(outcome,0),COALESCE(has_diff,0),source,EXISTS(SELECT 1 FROM history_lineage l WHERE l.project=?1 AND l.kind=2 AND l.local_row=agent_runs.rowid) FROM agent_runs WHERE project=?1 AND (?2=0 OR source=?2) ORDER BY stamp DESC,id DESC LIMIT 100",&[project,filter.map_or(0,|s|s as i64)])? {
                let [id,stamp,outcome,diff,source,imported] = row.as_slice() else {return Err(io::Error::other("Invalid agent run"));};
                let status = match outcome {1=>"completed",2=>"failed",3=>"interrupted",4=>"timed out",_=>"result unconfirmed"};
                events.push(Activity{imported:*imported!=0,order:*id,id:format!("run:{id}"),stamp:*stamp,source:provider_name(source),summary:format!("{status}{}",if *diff==1 {" · diff reported"}else{""})});
            }
        if filter.is_none() || filter == Some(Source::Codex) {
            for row in self.query_all("SELECT id,stamp,kind,decision,queued,COALESCE(run_id,0),EXISTS(SELECT 1 FROM history_lineage l WHERE l.project=?1 AND l.kind=1 AND l.local_row=decisions.rowid) FROM decisions WHERE project=?1 ORDER BY stamp DESC,id DESC LIMIT 100",&[project])? {
                let [id,stamp,kind,decision,queued,run,imported]=row.as_slice() else {return Err(io::Error::other("Invalid decision event"));};
                let action=match kind {1=>"command",2=>"file change",_=>"other request"};
                let outcome=match decision {0=>"declined",1=>"allowed once",2=>"policy denied",3=>"interrupted",_=>"unknown"};
                events.push(Activity{imported:*imported!=0,order:*id,id:format!("decision:{id}"),stamp:*stamp,source:"Codex",summary:format!("{}{action} · {outcome} · {}",linked(run),if *queued==1 {"queued at time"}else{"queue failed"})});
            }
        }
        if filter.is_none() {
            for row in self.query_all("SELECT id,stamp,COALESCE(flow,id),step,attempt,event,COALESCE(code,?2),recovered,EXISTS(SELECT 1 FROM history_lineage l WHERE l.project=?1 AND l.kind=4 AND l.local_row=flow_events.rowid) FROM flow_events WHERE project=?1 ORDER BY stamp DESC,id DESC LIMIT 100",&[project,i64::MIN])? {
                let [id,stamp,flow,step,attempt,event,code,recovered,imported]=row.as_slice() else {return Err(io::Error::other("Invalid workflow event"));};
                let mut summary=format!("flow:{flow}");
                if *step>0 {summary.push_str(&format!(" · step {step} · attempt {attempt}"));}
                if *recovered==1 {summary.push_str(" · recovered");}
                summary.push_str(" · ");
                summary.push_str(crate::workflow::activity::describe(*event));
                if *code!=i64::MIN {summary.push_str(&format!(" · exit {code}"));}
                events.push(Activity{imported:*imported!=0,order:*id,id:format!("event:{id}"),stamp:*stamp,source:"Workflow",summary});
            }
            for row in self.query_all("SELECT id,stamp,outcome,width,a,b,c,d,EXISTS(SELECT 1 FROM history_lineage l WHERE l.project=?1 AND l.kind=3 AND l.local_row=snapshot_tests.rowid) FROM snapshot_tests WHERE project=?1 ORDER BY stamp DESC,id DESC LIMIT 100", &[project])? {
                let [id,stamp,outcome,width,a,b,c,d,imported] = row.as_slice() else {return Err(io::Error::other("Invalid test event"));};
                let tree = match width {
                    40 => format!("{a:016x}{b:016x}{c:08x}"),
                    64 => format!("{a:016x}{b:016x}{c:016x}{d:016x}"),
                    _ => return Err(io::Error::other("Invalid tree length")),
                };
                let status = match outcome {1=>"verified at completion",2=>"exit 0, unverified",3=>"timed out",_=>"failed"};
                events.push(Activity{imported:*imported!=0,order:*id,id:format!("test:{id}"),stamp:*stamp,source:"Git test",summary:format!("{status} · tree {tree}")});
            }
        }
        events.sort_by(|a, b| {
            b.stamp
                .cmp(&a.stamp)
                .then_with(|| b.order.cmp(&a.order))
                .then_with(|| b.source.cmp(a.source))
        });
        events.truncate(limit);
        Ok(events)
    }

    pub fn recent_decisions(&self, project: i64) -> io::Result<Vec<String>> {
        let mut rows = Vec::new();
        let mut before = i64::MAX;
        for _ in 0..20 {
            let row=self.query("SELECT id,CAST(strftime('%Y%m%d',stamp,'unixepoch') AS INTEGER),CAST(strftime('%H%M%S',stamp,'unixepoch') AS INTEGER),kind,decision,queued FROM decisions WHERE project=?1 AND id<?2 ORDER BY id DESC LIMIT 1",&[project,before])?;
            let [id, date, time, kind, decision, queued] = row.as_slice() else {
                break;
            };
            before = *id;
            let target = match kind {
                1 => "command",
                2 => "file change",
                _ => "other request",
            };
            let action = match decision {
                0 => "declined",
                1 => "allowed once",
                2 => "policy denied",
                3 => "declined on interruption",
                _ => "unknown decision",
            };
            let delivery = if *queued == 1 {
                "queued"
            } else {
                "queue failed"
            };
            rows.push(format!("#{id} · {}-{:02}-{:02} {:02}:{:02}:{:02} UTC · Codex {target} · {action} · {delivery}",date/10000,date/100%100,date%100,time/10000,time/100%100,time%100));
        }
        Ok(rows)
    }

    pub fn record(
        &self,
        project: i64,
        source: Source,
        tokens: Option<u64>,
        usd: Option<f64>,
    ) -> io::Result<()> {
        self.record_for_run(project, source, (tokens, usd, false), None)
    }
    pub(crate) fn record_for_run(
        &self,
        project: i64,
        source: Source,
        (tokens, usd, partial): (Option<u64>, Option<f64>, bool),
        run: Option<i64>,
    ) -> io::Result<()> {
        let cost = usd
            .filter(|n| n.is_finite() && *n >= 0. && *n <= 1e8)
            .map(|v| (v * 1e6).round() as i64)
            .unwrap_or(-1);
        let tokens = tokens
            .filter(|n| *n <= 1_000_000_000)
            .map(|n| n as i64)
            .unwrap_or(-1);
        self.query("INSERT INTO usage(project,source,tokens,cost,run_id,cost_partial) VALUES(?1,?2,NULLIF(?3,-1),NULLIF(?4,-1),NULLIF(?5,0),?6)",&[project,source as i64,tokens,cost,run.unwrap_or(0),i64::from(partial && cost>=0)])?;
        Ok(())
    }

    /// Display and routing share one read snapshot, including the UTC period boundaries.
    pub fn overview(&self, project: i64) -> io::Result<Overview> {
        self.read_overview(project, || Ok(()))
    }

    fn read_overview(
        &self,
        project: i64,
        after_limits: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<Overview> {
        self.query("BEGIN", &[])?;
        let read = (|| {
            let limits = self.limits()?;
            after_limits()?;
            let now = self.now_seconds()?;
            let mut all = [Totals::default(); 2];
            let mut providers = SOURCES
                .into_iter()
                .map(|source| ProviderUsage {
                    source,
                    totals: [Totals::default(); 2],
                    latest_this_month: None,
                })
                .collect::<Vec<_>>();
            let rows=self.query_all(
                "WITH periods(period,cutoff) AS (
                    VALUES(0,datetime(?1,'unixepoch','start of day')),(1,datetime(?1,'unixepoch','start of month'))
                 ), scopes(global) AS (VALUES(0),(1))
                 SELECT period, CASE WHEN global=1 THEN 0 ELSE source END AS provider,
                    COUNT(*),COALESCE(SUM(tokens),0),COUNT(*)-COUNT(tokens),
                    COALESCE(SUM(cost),0),COUNT(*)-COUNT(CASE WHEN cost_partial=0 THEN cost END),
                    CAST(strftime('%s',MAX(stamp)) AS INTEGER)
                 FROM usage JOIN periods ON stamp>=cutoff JOIN scopes ON global=1 OR (project=?2 AND source>0)
                 GROUP BY period, provider",&[now,project])?;
            for row in rows {
                let [
                    period,
                    provider,
                    requests,
                    tokens,
                    missing_tokens,
                    micros,
                    missing_cost,
                    latest,
                ] = row[..]
                else {
                    return Err(io::Error::other("Invalid usage summary"));
                };
                let total = Totals {
                    requests: requests as u64,
                    tokens: tokens as u64,
                    missing_tokens: missing_tokens as u64,
                    micros: micros as u64,
                    missing_cost: missing_cost as u64,
                };
                if provider == 0 {
                    all[period as usize] = total;
                } else if let Some(entry) =
                    providers.iter_mut().find(|p| p.source as i64 == provider)
                {
                    entry.totals[period as usize] = total;
                    if period == 1 {
                        entry.latest_this_month = Some(latest);
                    }
                }
            }
            Ok(Overview {
                now,
                limits,
                all,
                providers,
            })
        })();
        self.query("ROLLBACK", &[])?;
        read
    }

    pub fn totals(
        &self,
        project: Option<i64>,
        source: Option<Source>,
        monthly: bool,
    ) -> io::Result<Totals> {
        let row=self.query("SELECT COUNT(*),COALESCE(SUM(tokens),0),COUNT(*)-COUNT(tokens),COALESCE(SUM(cost),0),COUNT(*)-COUNT(CASE WHEN cost_partial=0 THEN cost END) FROM usage WHERE stamp >= datetime('now',CASE WHEN ?1 THEN 'start of month' ELSE 'start of day' END) AND (?2 OR project=?3) AND (?4 OR source=?5)",&[monthly as i64,project.is_none() as i64,project.unwrap_or_default(),source.is_none() as i64,source.map_or(0,|s|s as i64)])?;
        match row.as_slice() {
            &[requests, tokens, missing_tokens, micros, missing_cost] => Ok(Totals {
                requests: requests as u64,
                tokens: tokens as u64,
                missing_tokens: missing_tokens as u64,
                micros: micros as u64,
                missing_cost: missing_cost as u64,
            }),
            _ => Err(io::Error::other("Invalid usage totals")),
        }
    }

    pub fn latest_usage_seconds(&self, project: i64, source: Source) -> io::Result<Option<i64>> {
        let row = self.query("SELECT CAST(strftime('%s',stamp) AS INTEGER) FROM usage WHERE project=?1 AND source=?2 ORDER BY stamp DESC LIMIT 1", &[project, source as i64])?;
        Ok(row.first().copied())
    }
    pub fn now_seconds(&self) -> io::Result<i64> {
        self.query("SELECT CAST(strftime('%s','now') AS INTEGER)", &[])?
            .first()
            .copied()
            .ok_or_else(|| io::Error::other("Clock unavailable"))
    }

    pub fn limits(&self) -> io::Result<(i64, i64)> {
        match self
            .query("SELECT daily,monthly FROM budgets WHERE id=1", &[])?
            .as_slice()
        {
            [] => Ok((0, 0)),
            &[d, m] if d >= 0 && m >= 0 => Ok((d, m)),
            _ => Err(io::Error::other("Invalid budget settings")),
        }
    }
    pub fn set_limits(&self, daily: i64, monthly: i64) -> io::Result<()> {
        if daily < 0 || monthly < 0 {
            return Err(io::Error::other("Budgets must be nonnegative"));
        }
        self.query(
            "INSERT OR REPLACE INTO budgets(id,daily,monthly) VALUES(1,?1,?2)",
            &[daily, monthly],
        )?;
        Ok(())
    }
    pub fn check_limit(&self) -> io::Result<()> {
        // Read both UTC cutoffs, limits and charges from one SQLite snapshot.
        let row = self.query(
            "SELECT daily, monthly,
             CASE WHEN daily > 0 THEN (SELECT COALESCE(SUM(cost),0) FROM usage
                 WHERE stamp >= datetime('now','start of day')) ELSE 0 END,
             CASE WHEN monthly > 0 THEN (SELECT COALESCE(SUM(cost),0) FROM usage
                 WHERE stamp >= datetime('now','start of month')) ELSE 0 END
             FROM budgets WHERE id=1",
            &[],
        )?;
        match row.as_slice() {
            [] => Ok(()),
            &[day, month, today, this_month]
                if day >= 0 && month >= 0 && today >= 0 && this_month >= 0 =>
            {
                if (day > 0 && today >= day) || (month > 0 && this_month >= month) {
                    return Err(io::Error::other(
                        "Recorded spending limit reached · review Usage",
                    ));
                }
                Ok(())
            }
            _ => Err(io::Error::other(
                "Invalid budget settings or recorded spending",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn task_matching_uses_explicit_difficulty_and_all_expertise_terms() {
        use crate::mission::{Difficulty, Engine, Mission};
        let mut mission = Mission::new(Path::new("."), "review").unwrap();
        mission
            .add("Reviewer", "review", Engine::Gemini, vec![])
            .unwrap();
        let profile = &mut mission.tasks[0].profile;
        profile.expertise = "trust build".into();
        assert_eq!(matching_provider(profile, None, "rust"), None);
        assert_eq!(matching_provider(profile, None, "UI"), None);
        assert_eq!(matching_provider(profile, None, ",/"), None);
        profile.expertise = "Rust, 코드 리뷰".into();
        assert_eq!(
            matching_provider(profile, None, "리뷰 RUST"),
            Some(Source::Gemini)
        );
        assert_eq!(
            matching_provider(profile, Some(Difficulty::Complex), "rust"),
            None
        );
        profile.difficulty = Some(Difficulty::Complex);
        assert_eq!(
            matching_provider(profile, Some(Difficulty::Complex), "rust"),
            Some(Source::Gemini)
        );
        assert_eq!(
            matching_provider(profile, Some(Difficulty::Routine), "rust"),
            None
        );
        assert_eq!(matching_provider(profile, None, "rust python"), None);
    }
    #[cfg(unix)]
    #[test]
    fn home_alias_resolves_but_usage_directory_and_database_links_are_rejected() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("kw-home-alias-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let home = root.join("home");
        let alias = root.join("alias");
        fs::create_dir(&home).unwrap();
        symlink(&home, &alias).unwrap();
        let dir = Ledger::path_in_home(&alias).unwrap();
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        let file = dir.join("usage.sqlite");
        assert_eq!(file, home.join(".kitweft/usage.sqlite"));
        drop(Ledger::open(&file).unwrap());
        let original = root.join("original.sqlite");
        fs::rename(&file, &original).unwrap();
        symlink(&original, &file).unwrap();
        assert!(Ledger::open(&file).is_err());
        fs::remove_file(file).unwrap();
        fs::remove_dir(home.join(".kitweft")).unwrap();
        symlink(&root, home.join(".kitweft")).unwrap();
        assert!(Ledger::path_in_home(&alias).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_complete_cost_history_can_estimate_a_request() {
        let mut t = Totals::default();
        assert_eq!(t.estimate_micros(), None);
        t.requests = 3;
        assert_eq!(t.estimate_micros(), Some(0));
        t.micros = 10;
        assert_eq!(t.estimate_micros(), Some(3));
        t.missing_cost = 1;
        assert_eq!(t.estimate_micros(), None);
    }

    #[test]
    fn recommendation_uses_fresh_records_and_recorded_budget_without_claiming_live_quota() {
        let fresh = Totals {
            requests: 2,
            tokens: 0,
            missing_tokens: 2,
            micros: 40_000,
            missing_cost: 0,
        };
        let old = Totals {
            requests: 10,
            tokens: 0,
            missing_tokens: 10,
            micros: 100_000,
            missing_cost: 0,
        };
        let rows = [
            (Source::Codex, old, Some(1)),
            (Source::Claude, fresh, Some(2_000_000)),
        ];
        let open = Remaining {
            recorded: Some(100_000),
            incomplete: false,
        };
        let no_limit = Remaining {
            recorded: None,
            incomplete: false,
        };
        assert_eq!(
            recommend_checked(&rows, Priority::Familiar, &open, &no_limit, 2_000_000),
            Recommendation::Source(Source::Claude)
        );
        let small = Remaining {
            recorded: Some(10_000),
            incomplete: false,
        };
        assert_eq!(
            recommend_checked(&rows, Priority::Familiar, &small, &no_limit, 2_000_000),
            Recommendation::BudgetInsufficient
        );
        let reached = Remaining {
            recorded: Some(0),
            incomplete: false,
        };
        assert_eq!(
            recommend_checked(&rows, Priority::Familiar, &reached, &no_limit, 2_000_000),
            Recommendation::BudgetReached
        );
        let unknown = Remaining {
            recorded: Some(100_000),
            incomplete: true,
        };
        assert_eq!(
            recommend_checked(&rows, Priority::Familiar, &unknown, &no_limit, 2_000_000),
            Recommendation::CostIncomplete
        );
        let missing = [(
            Source::Claude,
            Totals {
                requests: 2,
                missing_cost: 1,
                micros: 10_000,
                ..Totals::default()
            },
            Some(2_000_000),
        )];
        assert_eq!(
            recommend_checked(&missing, Priority::Familiar, &open, &no_limit, 2_000_000),
            Recommendation::CostIncomplete
        );
    }
    #[test]
    fn decisions_are_bounded_project_local_and_distinguish_queue_failure() {
        let db = Ledger::open(Path::new(":memory:")).unwrap();
        db.decision(2, RequestKind::Other, Decision::PolicyDenied, true, None)
            .unwrap();
        for _ in 0..24 {
            db.decision(1, RequestKind::Command, Decision::Declined, true, None)
                .unwrap();
        }
        db.decision(
            1,
            RequestKind::FileChange,
            Decision::AcceptedOnce,
            false,
            None,
        )
        .unwrap();
        let rows = db.recent_decisions(1).unwrap();
        assert_eq!(rows.len(), 20);
        assert!(rows[0].contains("file change · allowed once · queue failed"));
        assert!(rows[1].contains("command · declined · queued"));
        assert_eq!(db.recent_decisions(2).unwrap().len(), 1);
        assert!(db.recent_decisions(3).unwrap().is_empty());
        db.decision(3, RequestKind::Command, Decision::Interrupted, true, None)
            .unwrap();
        assert!(db.recent_decisions(3).unwrap()[0].contains("declined on interruption"));
    }

    #[test]
    fn partial_cost_counts_once_toward_caps_and_never_wins_price_routing() {
        let db = Ledger::open(Path::new(":memory:")).unwrap();
        let run = db.start_run(4, Source::OpenCode).unwrap();
        db.set_limits(125000, 0).unwrap();
        db.finish_run(
            4,
            run,
            Source::OpenCode,
            "completed",
            false,
            (None, Some(0.125), true),
        )
        .unwrap();
        let totals = db.totals(Some(4), Some(Source::OpenCode), false).unwrap();
        assert_eq!(
            (
                totals.requests,
                totals.micros,
                totals.missing_cost,
                totals.missing_tokens
            ),
            (1, 125000, 1, 1)
        );
        assert!(db.check_limit().is_err());
        assert!(remaining(200000, &totals).incomplete);
        assert_eq!(
            recommend(&[(Source::OpenCode, totals)], Priority::RecordedCost),
            None
        );
        assert!(
            db.timeline(4, None, 10)
                .unwrap()
                .iter()
                .any(|item| item.summary.contains("at least"))
        );
    }
    #[test]
    fn overview_matches_provider_totals_and_global_caps_at_refresh() {
        let db = Ledger::open(Path::new(":memory:")).unwrap();
        db.record(1, Source::Gemini, Some(3), Some(0.2)).unwrap();
        db.record(2, Source::Codex, None, None).unwrap();
        db.record_for_run(1, Source::OpenCode, (None, Some(0.02), true), None)
            .unwrap();
        db.set_limits(400_000, 650_000).unwrap();
        db.record(1, Source::Codex, Some(10), Some(0.4)).unwrap();
        let snapshot = db.overview(1).unwrap();
        assert_eq!(snapshot.limits, (400_000, 650_000));
        assert_eq!(snapshot.providers.len(), SOURCES.len());
        for (index, month) in [false, true].into_iter().enumerate() {
            assert_eq!(snapshot.all[index], db.totals(None, None, month).unwrap());
            for provider in &snapshot.providers {
                assert_eq!(
                    provider.totals[index],
                    db.totals(Some(1), Some(provider.source), month).unwrap()
                );
                assert_eq!(
                    provider.latest_this_month,
                    db.latest_usage_seconds(1, provider.source).unwrap()
                );
            }
        }
        assert_eq!(snapshot.all[0].requests, 4);
        db.query(
            "UPDATE usage SET stamp=datetime('now','start of month','-1 second') WHERE source=?",
            &[Source::Gemini as i64],
        )
        .unwrap();
        let old = db
            .overview(1)
            .unwrap()
            .providers
            .into_iter()
            .find(|item| item.source == Source::Gemini)
            .unwrap();
        assert_eq!(old.totals[1].requests, 0);
        assert!(old.latest_this_month.is_none());
    }
    #[test]
    fn overview_reads_budget_and_costs_from_one_snapshot_under_concurrent_writes() {
        let dir = std::env::temp_dir().join(format!(
            "kw-usage-snapshot-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.canonicalize().unwrap().join("test.sqlite");
        let reader = Ledger::open(&path).unwrap();
        reader.query("PRAGMA journal_mode=WAL", &[]).unwrap();
        let writer = Ledger::open(&path).unwrap();
        reader.set_limits(500_000, 0).unwrap();
        let before = reader
            .read_overview(1, || {
                writer.set_limits(100_000, 0)?;
                writer.record(1, Source::Codex, Some(42), Some(0.2))
            })
            .unwrap();
        assert_eq!((before.limits.0, before.all[0].micros), (500_000, 0));
        let after = reader.overview(1).unwrap();
        assert_eq!((after.limits.0, after.all[0].micros), (100_000, 200_000));
        assert!(
            reader
                .read_overview(1, || Err(io::Error::other("interrupted")))
                .is_err()
        );
        assert_eq!(reader.overview(1).unwrap().all[0].tokens, 42);
        drop(reader);
        drop(writer);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn costs_keep_unknown_values_and_scope_separate() {
        let db = Ledger::open(Path::new(":memory:")).unwrap();
        db.record(1, Source::Claude, Some(510), Some(0.125))
            .unwrap();
        db.record(2, Source::Codex, None, None).unwrap();
        db.record(1, Source::Gemini, Some(400), None).unwrap();
        let totals = db.totals(Some(1), None, false).unwrap();
        assert_eq!(
            (
                totals.requests,
                totals.tokens,
                totals.missing_cost,
                totals.micros
            ),
            (2, 910, 1, 125000)
        );
        assert_eq!(
            db.totals(None, Some(Source::Codex), true)
                .unwrap()
                .missing_tokens,
            1
        );
        db.set_limits(125000, 0).unwrap();
        assert!(db.check_limit().is_err());
        db.set_limits(0, 120000).unwrap();
        assert!(db.check_limit().is_err());
        db.set_limits(0, 0).unwrap();
        db.check_limit().unwrap();
        db.query("UPDATE usage SET stamp='2000-01-01 00:00:00'", &[])
            .unwrap();
        assert_eq!(db.totals(None, None, true).unwrap().requests, 0);
    }
    #[test]
    fn advice_respects_priority_and_missing_cost() {
        let rows = [
            (
                Source::Codex,
                Totals {
                    requests: 3,
                    missing_cost: 1,
                    micros: 200000,
                    ..Totals::default()
                },
            ),
            (
                Source::Claude,
                Totals {
                    requests: 2,
                    micros: 100000,
                    ..Totals::default()
                },
            ),
        ];
        assert_eq!(recommend(&rows, Priority::Familiar), Some(Source::Codex));
        assert_eq!(
            recommend(&rows, Priority::RecordedCost),
            Some(Source::Claude)
        );
        assert_eq!(remaining(100000, &rows[0].1).recorded, Some(0));
        assert!(remaining(100000, &rows[0].1).incomplete);
        assert_eq!(remaining(0, &rows[1].1).recorded, None);
    }
    #[test]
    fn implausible_token_counts_remain_unknown_without_breaking_totals() {
        let db = Ledger::open(Path::new(":memory:")).unwrap();
        for _ in 0..2 {
            db.record(1, Source::Claude, Some(i64::MAX as u64), None)
                .unwrap();
        }
        let total = db.totals(None, None, false).unwrap();
        assert_eq!(total.requests, 2);
        assert_eq!(total.missing_tokens, 2);
    }
}

#[cfg(test)]
mod timeline_tests {
    use super::*;
    #[test]
    fn failed_usage_migration_keeps_the_original_rows() {
        let db = Ledger::open_database(Path::new(":memory:")).unwrap();
        db.query("CREATE TABLE usage(project INTEGER,source INTEGER,stamp TEXT,tokens INTEGER,cost INTEGER,run_id INTEGER)", &[]).unwrap();
        db.query(
            "INSERT INTO usage(rowid,project,source,tokens) VALUES(73,42,1,999)",
            &[],
        )
        .unwrap();
        assert!(db.pin_usage_ids().is_err());
        assert_eq!(
            db.query("SELECT rowid,tokens FROM usage WHERE project=42", &[])
                .unwrap(),
            [73, 999]
        );
        assert_eq!(
            db.query(
                "SELECT count(*) FROM sqlite_master WHERE name='usage_with_ids'",
                &[]
            )
            .unwrap(),
            [0]
        );
        db.query("UPDATE usage SET stamp=CURRENT_TIMESTAMP", &[])
            .unwrap();
        db.pin_usage_ids().unwrap();
        assert_eq!(
            db.query("SELECT id,tokens FROM usage", &[]).unwrap(),
            [73, 999]
        );
    }
    #[test]
    fn legacy_usage_keeps_sparse_ids_across_vacuum_and_does_not_reuse_deleted_ids() {
        let dir = std::env::temp_dir().join(format!("kw-sparse-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.canonicalize().unwrap().join("sparse.sqlite");
        let db = Ledger::open_database(&path).unwrap();
        db.query("CREATE TABLE usage(project INTEGER,source INTEGER,stamp TEXT DEFAULT CURRENT_TIMESTAMP,tokens INTEGER,cost INTEGER)",&[]).unwrap();
        db.query(
            "INSERT INTO usage(rowid,project,source,tokens) VALUES(7,1,2,50),(25,1,3,60)",
            &[],
        )
        .unwrap();
        drop(db);
        let db = Ledger::open(&path).unwrap();
        db.query("VACUUM", &[]).unwrap();
        assert_eq!(
            db.query("SELECT id FROM usage WHERE tokens=50", &[])
                .unwrap(),
            [7]
        );
        db.query("DELETE FROM usage WHERE id=25", &[]).unwrap();
        db.record(1, Source::Claude, Some(80), None).unwrap();
        assert_eq!(
            db.query("SELECT id FROM usage WHERE tokens=80", &[])
                .unwrap(),
            [26]
        );
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn migrate_pre_run_history_without_guessing_links() {
        let root = std::env::temp_dir().join(format!("kw-legacy-runs-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.canonicalize().unwrap().join("legacy.sqlite");
        let db = Ledger::open_database(&path).unwrap();
        db.query("CREATE TABLE codex_runs(id INTEGER PRIMARY KEY, project INTEGER NOT NULL, stamp INTEGER DEFAULT 0, outcome INTEGER, has_diff INTEGER)",&[]).unwrap();
        db.query(
            "INSERT INTO codex_runs(id,project,outcome) VALUES(17,2,1)",
            &[],
        )
        .unwrap();
        db.query("CREATE TABLE usage(project INTEGER, source INTEGER, stamp TEXT DEFAULT CURRENT_TIMESTAMP, tokens INTEGER, cost INTEGER)", &[]).unwrap();
        db.query("CREATE TABLE decisions(id INTEGER PRIMARY KEY AUTOINCREMENT, project INTEGER, stamp INTEGER, kind INTEGER, decision INTEGER, queued INTEGER)", &[]).unwrap();
        db.query(
            "INSERT INTO usage(project,source,tokens) VALUES(1,1,42)",
            &[],
        )
        .unwrap();
        db.query("INSERT INTO decisions VALUES(1,1,123,1,1,1)", &[])
            .unwrap();
        drop(db);
        let db = Ledger::open(&path).unwrap();
        let existing = db.timeline(2, Some(Source::Codex), 10).unwrap();
        assert_eq!(existing[0].id, "run:17");
        assert_eq!(existing[0].summary, "completed");
        let run = db.start_codex(1).unwrap();
        assert_ne!(run, 17);
        drop(db);
        let db = Ledger::open(&path).unwrap();
        let events = db.timeline(1, None, 10).unwrap();
        assert_eq!(events.len(), 3);
        assert!(
            events
                .iter()
                .any(|e| e.id == "usage:1" && e.summary.starts_with("42 tokens"))
        );
        assert!(
            events
                .iter()
                .any(|e| e.id == "decision:1" && e.summary.starts_with("command"))
        );
        assert!(
            events
                .iter()
                .any(|e| e.id == format!("run:{run}") && e.summary == "result unconfirmed")
        );
        db.query("CREATE TRIGGER refuse_usage BEFORE INSERT ON usage BEGIN SELECT RAISE(ABORT,'test'); END", &[]).unwrap();
        assert!(
            db.finish_codex(1, run, "completed", false, Some(8))
                .is_err()
        );
        assert_eq!(
            db.query("SELECT count(*) FROM agent_runs WHERE outcome IS NULL", &[])
                .unwrap(),
            [1]
        );
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn codex_history_separates_approval_from_outcome_and_deduplicates_usage() {
        let db = Ledger::open(Path::new(":memory:")).unwrap();
        let run = db.start_codex(9).unwrap();
        db.decision(
            9,
            RequestKind::Command,
            Decision::AcceptedOnce,
            true,
            Some(run),
        )
        .unwrap();
        let events = db.timeline(9, None, 10).unwrap();
        assert!(events.iter().any(|e| e.summary == "result unconfirmed"));
        assert!(
            events
                .iter()
                .any(|e| e.summary.starts_with(&format!("run:{run} · command")))
        );
        assert!(
            db.finish_codex(8, run, "completed", false, Some(20))
                .is_err()
        );
        db.finish_codex(9, run, "interrupted", true, Some(7))
            .unwrap();
        assert!(
            db.finish_codex(9, run, "completed", false, Some(20))
                .is_err()
        );
        let events = db.timeline(9, Some(Source::Codex), 10).unwrap();
        assert_eq!(events.len(), 3);
        assert!(events.iter().any(|e|e.id==format!("run:{run}") && e.summary=="interrupted · diff reported"));
        assert!(
            events
                .iter()
                .any(|e| e.summary.starts_with(&format!("run:{run} · 7 tokens")))
        );
        assert!(db.timeline(8, None, 10).unwrap().is_empty());
        assert!(db.timeline(9, Some(Source::Claude), 10).unwrap().is_empty());
    }
    #[test]
    fn timeline_filters_project_source_and_has_stable_ids() {
        let root = std::env::temp_dir().join(format!("kw-timeline-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let db = Ledger::open(&root.join("usage.sqlite")).unwrap();
        db.record(1, Source::Claude, Some(8), None).unwrap();
        db.record(1, Source::Codex, None, Some(0.25)).unwrap();
        db.record(2, Source::Gemini, Some(9), Some(1.)).unwrap();
        db.decision(1, RequestKind::Command, Decision::Declined, false, None)
            .unwrap();
        let tree = "0000000000000000ffffffffffffffff0000abcd";
        let id = db.record_test(1, tree, Some(0), false, true).unwrap();
        let wide = "ff".repeat(32);
        db.record_test(1, &wide, Some(0), true, true).unwrap();
        db.record_test(2, tree, Some(1), false, true).unwrap();
        assert!(db.record_test(1, "bad", None, false, false).is_err());
        drop(db);
        let db = Ledger::open(&root.join("usage.sqlite")).unwrap();
        let rows = db.timeline(1, None, 20).unwrap();
        assert_eq!(rows.len(), 5);
        assert!(rows.iter().any(|e| e.id == id && e.summary.ends_with(tree)));
        assert!(
            rows.iter()
                .any(|e| e.summary.contains("timed out") && e.summary.ends_with(&wide))
        );
        assert!(
            rows.iter()
                .any(|e| e.source == "Claude" && e.summary.contains("cost unknown"))
        );
        assert!(
            rows.iter()
                .any(|e| e.id.starts_with("decision:") && e.summary.contains("declined"))
        );
        assert_eq!(db.timeline(1, Some(Source::Claude), 20).unwrap().len(), 1);
        assert_eq!(db.timeline(1, Some(Source::Codex), 20).unwrap().len(), 2);
        assert_eq!(db.timeline(1, None, 0).unwrap().len(), 0);
        assert!(
            rows.iter()
                .any(|e| e.summary.contains("$0.250000 recorded"))
        );
        assert_eq!(
            rows.iter().map(|e| e.id.clone()).collect::<Vec<_>>(),
            db.timeline(1, None, 20)
                .unwrap()
                .iter()
                .map(|e| e.id.clone())
                .collect::<Vec<_>>()
        );
        for _ in 0..11 {
            db.record(1, Source::Claude, Some(1), None).unwrap();
        }
        let claude = db.timeline(1, Some(Source::Claude), 20).unwrap();
        let ids = claude
            .iter()
            .take(11)
            .map(|e| e.id.strip_prefix("usage:").unwrap().parse::<i64>().unwrap())
            .collect::<Vec<_>>();
        assert!(ids.windows(2).all(|pair| pair[0] > pair[1]));
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }
}
