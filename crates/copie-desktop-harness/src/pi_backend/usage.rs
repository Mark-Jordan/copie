//! Durable daily token meter shared by the Bridge, the extension's dynamic
//! budget section and the per-project budget guard.
//!
//! Usage is persisted under `<state>/usage/<day>.json` (UTC day, matching the
//! wake-policy day boundary) so a restart never forgets what a project already
//! spent today. Counters are small and bounded; only the newest days are kept.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;
pub const SOFT_PERCENT: u64 = 80;
const USAGE_RETENTION_DAYS: i64 = 30;

static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DayUsage {
    pub day: i64,
    pub total_tokens: u64,
    pub by_project: BTreeMap<String, u64>,
    pub by_task: BTreeMap<String, u64>,
    pub by_session: BTreeMap<String, u64>,
    pub by_role: BTreeMap<String, u64>,
    pub updated_at_ms: i64,
}

impl DayUsage {
    pub fn project_tokens(&self, project_id: &str) -> u64 {
        self.by_project.get(project_id).copied().unwrap_or(0)
    }

    pub fn task_tokens(&self, task_id: &str) -> u64 {
        self.by_task.get(task_id).copied().unwrap_or(0)
    }

    pub fn role_tokens(&self, role: &str) -> u64 {
        self.by_role.get(role).copied().unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetLevel {
    Ok,
    Soft,
    Hard,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BudgetState {
    pub enabled: bool,
    pub used: u64,
    pub budget: u64,
    pub soft: u64,
    pub hard: u64,
    pub remaining: u64,
    pub level: BudgetLevel,
}

/// Evaluate a daily budget: soft 80% warns, hard 100% stops automatic work.
pub fn budget_state(used: u64, budget: u64) -> BudgetState {
    if budget == 0 {
        return BudgetState {
            enabled: false,
            used,
            budget: 0,
            soft: 0,
            hard: 0,
            remaining: 0,
            level: BudgetLevel::Ok,
        };
    }
    let soft = budget.saturating_mul(SOFT_PERCENT) / 100;
    let hard = budget;
    let level = if used >= hard {
        BudgetLevel::Hard
    } else if used >= soft {
        BudgetLevel::Soft
    } else {
        BudgetLevel::Ok
    };
    BudgetState {
        enabled: true,
        used,
        budget,
        soft,
        hard,
        remaining: budget.saturating_sub(used),
        level,
    }
}

pub fn day_number(now_ms: i64) -> i64 {
    now_ms.div_euclid(DAY_MS)
}

pub fn path_for(directory: &Path, day: i64) -> PathBuf {
    directory.join("usage").join(format!("{day}.json"))
}

fn load_path(path: &Path, day: i64) -> DayUsage {
    let Ok(text) = fs::read_to_string(path) else {
        return DayUsage {
            day,
            ..Default::default()
        };
    };
    let mut usage: DayUsage = serde_json::from_str(&text).unwrap_or_default();
    if usage.day != day {
        usage = DayUsage {
            day,
            ..Default::default()
        };
    }
    usage
}

/// Today's persisted counters for one state directory.
pub fn load_day_at(directory: &Path, now_ms: i64) -> DayUsage {
    let day = day_number(now_ms);
    load_path(&path_for(directory, day), day)
}

/// Add one assistant message's token usage to today's counters.
pub fn record_at(
    directory: &Path,
    now_ms: i64,
    project_id: Option<&str>,
    task_id: Option<&str>,
    session_id: &str,
    role: &str,
    tokens: u64,
) -> DayUsage {
    if tokens == 0 {
        return load_day_at(directory, now_ms);
    }
    let day = day_number(now_ms);
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let path = path_for(directory, day);
    let mut usage = load_path(&path, day);
    usage.day = day;
    usage.total_tokens = usage.total_tokens.saturating_add(tokens);
    if let Some(project_id) = project_id.filter(|id| !id.trim().is_empty()) {
        let counter = usage.by_project.entry(project_id.to_string()).or_default();
        *counter = counter.saturating_add(tokens);
    }
    if let Some(task_id) = task_id.filter(|id| !id.trim().is_empty()) {
        let counter = usage.by_task.entry(task_id.to_string()).or_default();
        *counter = counter.saturating_add(tokens);
    }
    if !session_id.trim().is_empty() {
        let counter = usage.by_session.entry(session_id.to_string()).or_default();
        *counter = counter.saturating_add(tokens);
    }
    if !role.trim().is_empty() {
        let counter = usage.by_role.entry(role.to_string()).or_default();
        *counter = counter.saturating_add(tokens);
    }
    usage.updated_at_ms = now_ms;
    write_atomic(&path, &usage);
    prune_old(directory, day);
    usage
}

fn write_atomic(path: &Path, usage: &DayUsage) {
    if let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let Ok(text) = serde_json::to_string_pretty(usage) else {
        return;
    };
    let temporary = path.with_extension("json.tmp");
    if fs::write(&temporary, text).is_ok() {
        let _ = fs::rename(&temporary, path);
    }
}

fn prune_old(directory: &Path, day: i64) {
    let usage_dir = directory.join("usage");
    let Ok(entries) = fs::read_dir(&usage_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|value| value.to_str()) else {
            continue;
        };
        let Ok(file_day) = stem.parse::<i64>() else {
            continue;
        };
        if day.saturating_sub(file_day) > USAGE_RETENTION_DAYS {
            let _ = fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_tokens_per_day_project_session_and_role() {
        let directory = tempfile::tempdir().unwrap();
        let now = 10 * DAY_MS + 5_000;
        record_at(directory.path(), now, Some("proj-1"), Some("task-1"), "lead-1", "project", 100);
        let after = record_at(
            directory.path(),
            now + 1_000,
            Some("proj-1"),
            Some("task-1"),
            "worker-1",
            "worker",
            40,
        );
        assert_eq!(after.day, 10);
        assert_eq!(after.total_tokens, 140);
        assert_eq!(after.project_tokens("proj-1"), 140);
        assert_eq!(after.project_tokens("missing"), 0);
        assert_eq!(after.role_tokens("worker"), 40);
        assert_eq!(after.task_tokens("task-1"), 140);
        assert_eq!(after.task_tokens("missing"), 0);
        assert_eq!(after.by_session.get("lead-1"), Some(&100));

        // A restart reads the persisted day back.
        let reloaded = load_day_at(directory.path(), now + 2_000);
        assert_eq!(reloaded, after);

        // The next UTC day starts from zero.
        let next = load_day_at(directory.path(), now + DAY_MS);
        assert_eq!(next.day, 11);
        assert_eq!(next.total_tokens, 0);
    }

    #[test]
    fn budgets_warn_at_eighty_percent_and_stop_at_one_hundred() {
        let disabled = budget_state(500, 0);
        assert!(!disabled.enabled);
        assert_eq!(disabled.level, BudgetLevel::Ok);

        assert_eq!(budget_state(79, 100).level, BudgetLevel::Ok);
        let soft = budget_state(80, 100);
        assert_eq!(soft.level, BudgetLevel::Soft);
        assert_eq!(soft.remaining, 20);
        let hard = budget_state(100, 100);
        assert_eq!(hard.level, BudgetLevel::Hard);
        assert_eq!(hard.remaining, 0);
        assert_eq!(budget_state(120, 100).level, BudgetLevel::Hard);
    }
}
