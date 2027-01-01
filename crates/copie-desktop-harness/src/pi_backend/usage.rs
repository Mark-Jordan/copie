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

/// Billing weights for the derived billable-token equivalent, as a percent of
/// one uncached input token. A cached input token is usually a fraction of the
/// input price and a cache write a small premium, so raw throughput
/// (`total_tokens`) overstates spend heavily when prompt caching is working.
/// The weights are provider-agnostic defaults; all raw splits are stored too,
/// so a different price table can be recomputed later without losing data.
pub const CACHE_READ_BILLABLE_PERCENT: u64 = 10;
pub const CACHE_WRITE_BILLABLE_PERCENT: u64 = 125;

static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// One assistant message's token sample, as reported by pi's `usage` object.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UsageSample {
    /// Uncached input tokens.
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
    /// Provider-reported cost when available (zero when the provider omits it).
    pub cost_usd: f64,
}

fn scale(tokens: u64, percent: u64) -> u64 {
    tokens
        .saturating_mul(percent)
        .saturating_add(50)
        .div_euclid(100)
}

impl UsageSample {
    /// Raw throughput: input + output + cache read + cache write. This is the
    /// number the old meter stored and still used for the legacy counters.
    pub fn raw_tokens(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }

    /// Billable-token equivalent: uncached input + output + discounted cache
    /// reads + cache-write premium.
    pub fn billable_tokens(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(scale(self.cache_read, CACHE_READ_BILLABLE_PERCENT))
            .saturating_add(scale(self.cache_write, CACHE_WRITE_BILLABLE_PERCENT))
    }

    pub fn cost_micros(&self) -> u64 {
        if !self.cost_usd.is_finite() || self.cost_usd <= 0.0 {
            return 0;
        }
        (self.cost_usd * 1_000_000.0).round().min(u64::MAX as f64) as u64
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DayUsage {
    pub day: i64,
    /// Raw throughput (legacy counter, sum of input/output/cache read/cache write).
    pub total_tokens: u64,
    pub by_project: BTreeMap<String, u64>,
    pub by_task: BTreeMap<String, u64>,
    pub by_session: BTreeMap<String, u64>,
    pub by_role: BTreeMap<String, u64>,
    /// Cost Meter v2: split counters for the day.
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    /// Derived billable-token equivalent (see `UsageSample::billable_tokens`).
    pub billable_tokens: u64,
    /// Provider-reported cost in micro-USD when the provider sends one.
    pub reported_cost_micros: u64,
    pub billable_by_project: BTreeMap<String, u64>,
    pub billable_by_task: BTreeMap<String, u64>,
    pub billable_by_session: BTreeMap<String, u64>,
    pub billable_by_role: BTreeMap<String, u64>,
    pub updated_at_ms: i64,
}

fn billable_map_value(map: &BTreeMap<String, u64>, key: &str, legacy: u64) -> u64 {
    map.get(key)
        .copied()
        .unwrap_or_else(|| if legacy > 0 { legacy } else { 0 })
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

    /// Billable-equivalent tokens for a project. Files written by an older
    /// build have no billable maps; they fall back to the raw counter so a
    /// same-day upgrade never resets a budget to zero.
    pub fn billable_project_tokens(&self, project_id: &str) -> u64 {
        if self.billable_tokens == 0 && self.total_tokens > 0 {
            return self.project_tokens(project_id);
        }
        billable_map_value(&self.billable_by_project, project_id, 0)
    }

    pub fn billable_task_tokens(&self, task_id: &str) -> u64 {
        if self.billable_tokens == 0 && self.total_tokens > 0 {
            return self.task_tokens(task_id);
        }
        billable_map_value(&self.billable_by_task, task_id, 0)
    }

    pub fn billable_role_tokens(&self, role: &str) -> u64 {
        if self.billable_tokens == 0 && self.total_tokens > 0 {
            return self.role_tokens(role);
        }
        billable_map_value(&self.billable_by_role, role, 0)
    }

    /// Cache read tokens as a percent of the prompt (uncached input + cache
    /// reads); 0 when nothing has been recorded yet.
    pub fn cache_hit_percent(&self) -> u64 {
        let prompt = self.input_tokens.saturating_add(self.cache_read_tokens);
        if prompt == 0 {
            return 0;
        }
        self.cache_read_tokens.saturating_mul(100) / prompt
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

/// Add one raw token count without a cache/model split. Kept for legacy
/// callers and tests; the Bridge records real messages through
/// `record_sample_at` so the split counters and billable equivalent stay exact.
pub fn record_at(
    directory: &Path,
    now_ms: i64,
    project_id: Option<&str>,
    task_id: Option<&str>,
    session_id: &str,
    role: &str,
    tokens: u64,
) -> DayUsage {
    record_sample_at(
        directory,
        now_ms,
        project_id,
        task_id,
        session_id,
        role,
        UsageSample {
            input: tokens,
            ..Default::default()
        },
    )
}

/// Add one assistant message's usage sample to today's counters.
pub fn record_sample_at(
    directory: &Path,
    now_ms: i64,
    project_id: Option<&str>,
    task_id: Option<&str>,
    session_id: &str,
    role: &str,
    sample: UsageSample,
) -> DayUsage {
    let raw = sample.raw_tokens();
    if raw == 0 && sample.reasoning == 0 && sample.cost_micros() == 0 {
        return load_day_at(directory, now_ms);
    }
    let billable = sample.billable_tokens();
    let day = day_number(now_ms);
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let path = path_for(directory, day);
    let mut usage = load_path(&path, day);
    usage.day = day;
    usage.total_tokens = usage.total_tokens.saturating_add(raw);
    usage.input_tokens = usage.input_tokens.saturating_add(sample.input);
    usage.output_tokens = usage.output_tokens.saturating_add(sample.output);
    usage.cache_read_tokens = usage.cache_read_tokens.saturating_add(sample.cache_read);
    usage.cache_write_tokens = usage.cache_write_tokens.saturating_add(sample.cache_write);
    usage.reasoning_tokens = usage.reasoning_tokens.saturating_add(sample.reasoning);
    usage.billable_tokens = usage.billable_tokens.saturating_add(billable);
    usage.reported_cost_micros = usage
        .reported_cost_micros
        .saturating_add(sample.cost_micros());
    let add = |map: &mut BTreeMap<String, u64>, key: Option<&str>, amount: u64| {
        if let Some(key) = key.filter(|key| !key.trim().is_empty()) {
            let counter = map.entry(key.to_string()).or_default();
            *counter = counter.saturating_add(amount);
        }
    };
    add(&mut usage.by_project, project_id, raw);
    add(&mut usage.by_task, task_id, raw);
    add(&mut usage.by_session, Some(session_id), raw);
    add(&mut usage.by_role, Some(role), raw);
    add(&mut usage.billable_by_project, project_id, billable);
    add(&mut usage.billable_by_task, task_id, billable);
    add(&mut usage.billable_by_session, Some(session_id), billable);
    add(&mut usage.billable_by_role, Some(role), billable);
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

    #[test]
    fn sample_keeps_raw_and_billable_tokens_with_cache_hit_ratio() {
        let directory = tempfile::tempdir().unwrap();
        let now = 12 * DAY_MS + 1_000;
        let sample = UsageSample {
            input: 1_000,
            output: 500,
            cache_read: 10_000,
            cache_write: 400,
            reasoning: 120,
            cost_usd: 0.25,
        };
        let day = record_sample_at(
            directory.path(),
            now,
            Some("proj-1"),
            Some("task-1"),
            "worker-1",
            "worker",
            sample,
        );
        // Raw throughput keeps the old meaning: 1000 + 500 + 10000 + 400.
        assert_eq!(day.total_tokens, 11_900);
        assert_eq!(day.input_tokens, 1_000);
        assert_eq!(day.output_tokens, 500);
        assert_eq!(day.cache_read_tokens, 10_000);
        assert_eq!(day.cache_write_tokens, 400);
        assert_eq!(day.reasoning_tokens, 120);
        // Billable equivalent: 1000 + 500 + 10000*10% + 400*125% = 3000.
        assert_eq!(day.billable_tokens, 3_000);
        assert_eq!(day.reported_cost_micros, 250_000);
        assert_eq!(day.cache_hit_percent(), 90);
        assert_eq!(day.billable_project_tokens("proj-1"), 3_000);
        assert_eq!(day.billable_task_tokens("task-1"), 3_000);
        assert_eq!(day.billable_role_tokens("worker"), 3_000);
        assert_eq!(day.project_tokens("proj-1"), 11_900);

        // A legacy day file without billable maps falls back to raw counters.
        let legacy = DayUsage {
            day: 12,
            total_tokens: 500,
            by_project: BTreeMap::from([("proj-1".to_string(), 500)]),
            ..Default::default()
        };
        assert_eq!(legacy.billable_project_tokens("proj-1"), 500);
        assert_eq!(legacy.cache_hit_percent(), 0);
    }
}
