//! Agent-to-agent message envelope, delivery policy, and the result evidence
//! checks from the test-integrity contract.
//!
//! The delivery policy is pure logic: merge windows, dedupe, wake cooldown and
//! the daily wake cap. The Bridge calls it before deciding whether a report
//! wakes the recipient or just waits in its pending queue.

use super::projects::new_id;
use super::subagents::{now_ms, state_dir};

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const KIND_TASK: &str = "task";
pub const KIND_ANSWER: &str = "answer";
pub const KIND_RESULT: &str = "result";
pub const KIND_PROGRESS: &str = "progress";
pub const KIND_QUESTION: &str = "question";
pub const KIND_BLOCKED: &str = "blocked";
pub const KIND_CLARIFY: &str = "clarify";
pub const KIND_CLARIFY_ANSWER: &str = "clarify_answer";
pub const KIND_NOTICE: &str = "notice";

pub const KINDS: [&str; 9] = [
    KIND_TASK,
    KIND_ANSWER,
    KIND_RESULT,
    KIND_PROGRESS,
    KIND_QUESTION,
    KIND_BLOCKED,
    KIND_CLARIFY,
    KIND_CLARIFY_ANSWER,
    KIND_NOTICE,
];

/// Kinds allowed to start a turn on an idle recipient. `progress` and
/// `notice` never wake anyone.
pub const WAKE_KINDS: [&str; 5] = [
    KIND_RESULT,
    KIND_BLOCKED,
    KIND_QUESTION,
    KIND_CLARIFY,
    KIND_CLARIFY_ANSWER,
];

pub const SUMMARY_MAX_CHARS: usize = 800;
/// `progress`, `clarify` and `clarify_answer` stay within 400 characters.
pub const SHORT_SUMMARY_MAX_CHARS: usize = 400;
pub const WAKE_COOLDOWN_MS: i64 = 60_000;
pub const DAILY_WAKE_LIMIT: u32 = 50;
pub const PROGRESS_MERGE_WINDOW_MS: i64 = 30_000;
pub const RESULT_BATCH_WINDOW_MS: i64 = 5_000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const SEEN_ID_LIMIT: usize = 4096;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Message {
    pub msg_id: String,
    /// One of [`KINDS`].
    pub kind: String,
    pub from_session_id: String,
    pub to_session_id: String,
    pub project_id: Option<String>,
    pub question_id: Option<String>,
    pub reply_to: Option<String>,
    pub clarify_round: Option<u32>,
    /// Only a suggestion from the Project Lead; never a command.
    pub needs_user: Option<bool>,
    pub summary: String,
    pub body: Option<String>,
    pub options: Option<Vec<super::questions::QuestionOption>>,
    pub recommendation: Option<String>,
    pub basis: Option<String>,
    /// `blocking` or `non_blocking`.
    pub urgency: Option<String>,
    pub verification_level: Option<String>,
    pub test_evidence: Option<Vec<TestEvidence>>,
    pub test_changes: Option<Vec<TestChange>>,
    pub test_integrity: Option<TestIntegrity>,
    pub acceptance_evidence: Option<Vec<AcceptanceEvidence>>,
    pub independent_verification: Option<IndependentVerification>,
    pub created_at_ms: i64,
}

impl Default for Message {
    fn default() -> Self {
        Self {
            msg_id: new_id("msg"),
            kind: KIND_NOTICE.into(),
            from_session_id: String::new(),
            to_session_id: String::new(),
            project_id: None,
            question_id: None,
            reply_to: None,
            clarify_round: None,
            needs_user: None,
            summary: String::new(),
            body: None,
            options: None,
            recommendation: None,
            basis: None,
            urgency: None,
            verification_level: None,
            test_evidence: None,
            test_changes: None,
            test_integrity: None,
            acceptance_evidence: None,
            independent_verification: None,
            created_at_ms: 0,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TestEvidence {
    pub command: String,
    pub exit_code: i32,
    pub result_summary: String,
    pub passed: u32,
    pub failed: u32,
    pub skipped: u32,
    pub refs: Vec<String>,
    pub log_path: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TestChange {
    pub files: Vec<String>,
    pub reason: String,
    pub spec_ref: String,
    pub assertions_changed: bool,
    pub coverage_preserved: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TestIntegrity {
    pub no_gaming: bool,
    pub skipped_tests_reason: Option<String>,
    pub unverified_items: Vec<String>,
    pub manual_checks: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AcceptanceEvidence {
    pub criterion_id: String,
    /// `pass`, `fail`, or `partial`.
    pub result: String,
    /// `unit`, `integration`, `e2e`, `manual`, `contract`, `migration`,
    /// `screenshot`, or `refs`.
    pub evidence_type: String,
    pub evidence: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct IndependentVerification {
    pub by_worker_function: String,
    pub worker_id: String,
    pub result: String,
    pub refs: Vec<String>,
}

pub fn is_known_kind(kind: &str) -> bool {
    KINDS.contains(&kind)
}

pub fn should_wake_kind(kind: &str) -> bool {
    WAKE_KINDS.contains(&kind)
}

/// Shorten a summary to its kind's character budget.
pub fn bound_summary(kind: &str, text: &str) -> String {
    let limit = match kind {
        KIND_PROGRESS | KIND_CLARIFY | KIND_CLARIFY_ANSWER => SHORT_SUMMARY_MAX_CHARS,
        _ => SUMMARY_MAX_CHARS,
    };
    let trimmed = text.trim();
    if trimmed.chars().count() <= limit {
        return trimmed.to_string();
    }
    let mut cut: String = trimmed.chars().take(limit.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// Turn `report` RPC params into a [`Message`].
pub fn message_from_report(
    from_session_id: &str,
    to_session_id: &str,
    project_id: Option<String>,
    params: &Value,
) -> Result<Message, String> {
    let kind = params
        .get("kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
        .unwrap_or(KIND_PROGRESS)
        .to_string();
    if !is_known_kind(&kind) {
        return Err(format!("E_LIMIT: unknown message kind {kind}"));
    }
    let summary = params
        .get("summary")
        .or_else(|| params.get("message"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    let text = |key: &str| {
        params
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let evidence = parse_result_evidence(params);
    Ok(Message {
        msg_id: new_id("msg"),
        kind,
        from_session_id: from_session_id.to_string(),
        to_session_id: to_session_id.to_string(),
        project_id,
        question_id: text("question_id"),
        reply_to: text("reply_to"),
        clarify_round: params
            .get("clarify_round")
            .and_then(Value::as_u64)
            .map(|round| round as u32),
        needs_user: params.get("needs_user").and_then(Value::as_bool),
        summary,
        body: text("body"),
        options: super::questions::parse_options(params).ok(),
        recommendation: text("recommendation"),
        basis: text("basis"),
        urgency: text("urgency"),
        verification_level: evidence.verification_level,
        test_evidence: evidence.test_evidence,
        test_changes: evidence.test_changes,
        test_integrity: evidence.test_integrity,
        acceptance_evidence: evidence.acceptance_evidence,
        independent_verification: evidence.independent_verification,
        created_at_ms: now_ms(),
    })
}

/// The 7.10 result fields, parsed leniently for storage and forwarded on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResultEvidence {
    pub verification_level: Option<String>,
    pub test_evidence: Option<Vec<TestEvidence>>,
    pub test_changes: Option<Vec<TestChange>>,
    pub test_integrity: Option<TestIntegrity>,
    pub acceptance_evidence: Option<Vec<AcceptanceEvidence>>,
    pub independent_verification: Option<IndependentVerification>,
}

fn parse_array<T: serde::de::DeserializeOwned>(params: &Value, key: &str) -> Option<Vec<T>> {
    let value = params.get(key)?;
    if value.is_null() {
        return None;
    }
    serde_json::from_value(value.clone()).ok()
}

pub fn parse_result_evidence(params: &Value) -> ResultEvidence {
    ResultEvidence {
        verification_level: params
            .get("verification_level")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|level| !level.is_empty())
            .map(str::to_string),
        test_evidence: parse_array(params, "test_evidence"),
        test_changes: parse_array(params, "test_changes"),
        test_integrity: params
            .get("test_integrity")
            .filter(|value| value.is_object())
            .and_then(|value| serde_json::from_value(value.clone()).ok()),
        acceptance_evidence: parse_array(params, "acceptance_evidence"),
        independent_verification: params
            .get("independent_verification")
            .filter(|value| value.is_object())
            .and_then(|value| serde_json::from_value(value.clone()).ok()),
    }
}

fn non_empty(value: &Value, key: &str) -> bool {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|text| !text.is_empty())
}

const ACCEPTANCE_RESULTS: [&str; 3] = ["pass", "fail", "partial"];
const EVIDENCE_TYPES: [&str; 8] = [
    "unit",
    "integration",
    "e2e",
    "manual",
    "contract",
    "migration",
    "screenshot",
    "refs",
];

/// Enforce the test-integrity contract on a `result` report.
///
/// The Bridge checks fields, presence and declarations; it cannot prove a test
/// is meaningful — that stays with the independent verifier/reviewer and the
/// person's acceptance. Only code-writing workers (`dev`, `general`) must carry
/// evidence; a legacy record without a `worker_function` keeps working.
pub fn validate_result_evidence(
    role: &str,
    worker_function: Option<&str>,
    params: &Value,
) -> Result<ResultEvidence, String> {
    let evidence = parse_result_evidence(params);
    let function = worker_function.unwrap_or_default();
    let code_writing = role == "worker" && matches!(function, "dev" | "general");
    if !code_writing {
        return Ok(evidence);
    }

    // A dev result must carry a real command and a no-gaming declaration.
    let raw_evidence = params.get("test_evidence");
    let Some(entries) = raw_evidence.and_then(Value::as_array) else {
        return Err(
            "E_TEST_EVIDENCE_REQUIRED: a code result must include test_evidence with the commands that ran"
                .into(),
        );
    };
    if entries.is_empty() {
        return Err("E_TEST_EVIDENCE_REQUIRED: test_evidence is empty".into());
    }
    for (index, entry) in entries.iter().enumerate() {
        if !non_empty(entry, "command") {
            return Err(format!(
                "E_TEST_EVIDENCE_REQUIRED: test_evidence[{}] has no command",
                index
            ));
        }
        if entry.get("exit_code").and_then(Value::as_i64).is_none() {
            return Err(format!(
                "E_TEST_EVIDENCE_REQUIRED: test_evidence[{}] has no exit_code",
                index
            ));
        }
    }
    let integrity_raw = params.get("test_integrity");
    let Some(integrity) = integrity_raw.filter(|value| value.is_object()) else {
        return Err(
            "E_TEST_EVIDENCE_REQUIRED: a code result must include a test_integrity declaration".into(),
        );
    };
    let Some(no_gaming) = integrity.get("no_gaming").and_then(Value::as_bool) else {
        return Err(
            "E_TEST_EVIDENCE_REQUIRED: test_integrity must declare no_gaming".into(),
        );
    };
    if !no_gaming {
        return Err(
            "E_TEST_INTEGRITY: test_integrity declares no_gaming=false; weakening or skipping tests is not acceptable"
                .into(),
        );
    }
    let parsed_integrity = evidence.test_integrity.clone().unwrap_or_default();
    let skipped_reason = parsed_integrity
        .skipped_tests_reason
        .as_deref()
        .map(str::trim)
        .filter(|reason| !reason.is_empty());
    if let Some(changes) = params.get("test_changes").and_then(Value::as_array) {
        for (index, change) in changes.iter().enumerate() {
            for key in ["reason", "spec_ref"] {
                if !non_empty(change, key) {
                    return Err(format!(
                        "E_TEST_INTEGRITY: test_changes[{}] must explain {key} when tests change",
                        index
                    ));
                }
            }
            if change.get("assertions_changed").and_then(Value::as_bool).is_none() {
                return Err(format!(
                    "E_TEST_INTEGRITY: test_changes[{}] must state assertions_changed",
                    index
                ));
            }
        }
    }
    let any_skipped = entries
        .iter()
        .any(|entry| entry.get("skipped").and_then(Value::as_u64).unwrap_or(0) > 0);
    if any_skipped && skipped_reason.is_none() {
        return Err(
            "E_TEST_INTEGRITY: skipped tests must be declared in test_integrity.skipped_tests_reason"
                .into(),
        );
    }
    let level = evidence.verification_level.as_deref().unwrap_or("");
    if !matches!(level, "" | "low" | "medium" | "high") {
        return Err(format!(
            "E_TEST_INTEGRITY: unknown verification_level {level}"
        ));
    }
    if level == "high" {
        let acceptance = params
            .get("acceptance_evidence")
            .and_then(Value::as_array)
            .filter(|items| !items.is_empty())
            .ok_or_else(|| {
                "E_TEST_EVIDENCE_REQUIRED: a high-risk result must map acceptance_evidence to every criterion"
                    .to_string()
            })?;
        for (index, item) in acceptance.iter().enumerate() {
            for key in ["criterion_id", "evidence"] {
                if !non_empty(item, key) {
                    return Err(format!(
                        "E_TEST_EVIDENCE_REQUIRED: acceptance_evidence[{}] is missing {key}",
                        index
                    ));
                }
            }
            let result = item.get("result").and_then(Value::as_str).unwrap_or_default();
            if !ACCEPTANCE_RESULTS.contains(&result) {
                return Err(format!(
                    "E_TEST_EVIDENCE_REQUIRED: acceptance_evidence[{}] has unknown result {result}",
                    index
                ));
            }
            let evidence_type = item
                .get("evidence_type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !EVIDENCE_TYPES.contains(&evidence_type) {
                return Err(format!(
                    "E_TEST_EVIDENCE_REQUIRED: acceptance_evidence[{}] has unknown evidence_type {evidence_type}",
                    index
                ));
            }
        }
        let independent = params
            .get("independent_verification")
            .filter(|value| value.is_object())
            .filter(|value| {
                non_empty(value, "worker_id") && non_empty(value, "result")
            });
        let exempt = non_empty(params, "verification_exemption");
        if independent.is_none() && !exempt {
            return Err(
                "E_TEST_INTEGRITY: a high-risk result needs independent_verification or an explicit verification_exemption"
                    .into(),
            );
        }
    }
    Ok(evidence)
}

/// Append one JSON line to an audit file in `directory`, trimming the file to
/// its rolling bounds. Never records secrets or full logs.
pub fn append_audit_line_at(
    directory: &Path,
    file: &str,
    entry: &Value,
    max_bytes: u64,
    max_lines: usize,
) {
    if fs::create_dir_all(directory).is_err() {
        return;
    }
    let path = directory.join(file);
    let mut line = serde_json::to_string(entry).unwrap_or_default();
    line.push('\n');
    if let Ok(mut text) = fs::read_to_string(&path) {
        text.push_str(&line);
        // Rolling bounds: keep the most recent lines within the size budget.
        let mut lines: Vec<&str> = text.lines().collect();
        if lines.len() > max_lines {
            lines.drain(..lines.len() - max_lines);
        }
        let mut trimmed = lines.join("\n");
        trimmed.push('\n');
        while trimmed.len() as u64 > max_bytes {
            match trimmed.find('\n') {
                Some(index) if index + 1 < trimmed.len() => trimmed.drain(..=index),
                _ => break,
            };
        }
        let temporary = path.with_extension("jsonl.tmp");
        if fs::write(&temporary, trimmed).is_ok() {
            let _ = fs::rename(&temporary, &path);
        }
        return;
    }
    let _ = fs::write(&path, line);
}

/// Append to `<state>/audit/<file>` with the shared rolling bounds.
pub fn append_audit_line(file: &str, entry: &Value, max_bytes: u64, max_lines: usize) {
    append_audit_line_at(&state_dir().join("audit"), file, entry, max_bytes, max_lines);
}

/// Record a test-integrity decision (rejection, suspicious change, or a
/// high-risk verification outcome) for later review.
pub fn audit_test_integrity(entry: &Value) {
    append_audit_line("test_integrity.jsonl", entry, 1_000_000, 2_000);
}

/// The same audit entry written under a chosen state directory (tests).
pub fn audit_test_integrity_at(state: &Path, entry: &Value) {
    append_audit_line_at(
        &state.join("audit"),
        "test_integrity.jsonl",
        entry,
        1_000_000,
        2_000,
    );
}

/// How a message should be delivered after policy checks.
#[derive(Clone, Debug)]
pub struct DeliveryDecision {
    /// Start a turn on an idle recipient.
    pub wake: bool,
    /// The same `msg_id` was already accepted.
    pub duplicate: bool,
    /// An earlier pending progress message this one replaces.
    pub replaces: Option<Message>,
    /// The message after summary bounding.
    pub message: Message,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyConfig {
    pub background_wake: bool,
    pub wake_cooldown_ms: i64,
    pub daily_wake_limit: u32,
    pub progress_merge_window_ms: i64,
    pub result_batch_window_ms: i64,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            background_wake: true,
            wake_cooldown_ms: WAKE_COOLDOWN_MS,
            daily_wake_limit: DAILY_WAKE_LIMIT,
            progress_merge_window_ms: PROGRESS_MERGE_WINDOW_MS,
            result_batch_window_ms: RESULT_BATCH_WINDOW_MS,
        }
    }
}

/// Pure delivery policy: dedupe, progress merge, wake cooldown and the daily
/// wake cap. Counters live in memory and reset at each local day boundary.
pub struct DeliveryPolicy {
    config: PolicyConfig,
    seen: HashSet<String>,
    progress: HashMap<String, (Message, i64)>,
    last_wake_ms: HashMap<String, i64>,
    day: i64,
    wakes_today: u32,
}

impl Default for DeliveryPolicy {
    fn default() -> Self {
        Self::new(PolicyConfig::default())
    }
}

impl DeliveryPolicy {
    pub fn new(config: PolicyConfig) -> Self {
        Self {
            config,
            seen: HashSet::new(),
            progress: HashMap::new(),
            last_wake_ms: HashMap::new(),
            day: i64::MIN,
            wakes_today: 0,
        }
    }

    pub fn config(&self) -> &PolicyConfig {
        &self.config
    }

    pub fn set_background_wake(&mut self, enabled: bool) {
        self.config.background_wake = enabled;
    }

    pub fn wakes_today(&self) -> u32 {
        self.wakes_today
    }

    fn roll_day(&mut self, now_ms: i64) {
        let day = now_ms.div_euclid(DAY_MS);
        if day != self.day {
            self.day = day;
            self.wakes_today = 0;
            self.last_wake_ms.clear();
        }
    }

    /// Whether an idle recipient may be woken for this message now.
    pub fn wake_allowed(&self, kind: &str, recipient: &str, now_ms: i64) -> bool {
        if !self.config.background_wake || !should_wake_kind(kind) {
            return false;
        }
        if self.day != now_ms.div_euclid(DAY_MS) {
            return self.wakes_today < self.config.daily_wake_limit;
        }
        if self.wakes_today >= self.config.daily_wake_limit {
            return false;
        }
        match self.last_wake_ms.get(recipient) {
            Some(last) => now_ms.saturating_sub(*last) >= self.config.wake_cooldown_ms,
            None => true,
        }
    }

    /// Accept a message: bound its summary, drop duplicates, merge progress and
    /// decide whether it may wake the recipient.
    pub fn accept(&mut self, mut message: Message, now_ms: i64) -> DeliveryDecision {
        self.roll_day(now_ms);
        message.created_at_ms = if message.created_at_ms > 0 {
            message.created_at_ms
        } else {
            now_ms
        };
        message.summary = bound_summary(&message.kind, &message.summary);
        if !self.seen.insert(message.msg_id.clone()) {
            return DeliveryDecision {
                wake: false,
                duplicate: true,
                replaces: None,
                message,
            };
        }
        if self.seen.len() > SEEN_ID_LIMIT {
            // Keep memory bounded; the oldest entries are the least useful.
            let keep: Vec<String> = self.seen.iter().take(SEEN_ID_LIMIT / 2).cloned().collect();
            self.seen = keep.into_iter().collect();
        }
        let recipient = message.to_session_id.clone();
        let mut replaces = None;
        if message.kind == KIND_PROGRESS {
            let window = self.config.progress_merge_window_ms;
            if let Some((previous, at)) = self.progress.get(&recipient)
                && now_ms.saturating_sub(*at) <= window
            {
                replaces = Some(previous.clone());
            }
            self.progress.insert(recipient.clone(), (message.clone(), now_ms));
        }
        let wake = self.wake_allowed(&message.kind, &recipient, now_ms);
        if wake {
            self.wakes_today += 1;
            self.last_wake_ms.insert(recipient, now_ms);
        }
        DeliveryDecision {
            wake,
            duplicate: false,
            replaces,
            message,
        }
    }

    /// Record that a message was queued without a policy decision (a direct
    /// user-visible inject never counts as a background wake).
    pub fn note_delivered(&mut self, recipient: &str, now_ms: i64) {
        self.roll_day(now_ms);
        self.last_wake_ms.insert(recipient.to_string(), now_ms);
    }

    /// The latest merged progress for a recipient, if one is waiting.
    pub fn pending_progress(&self, recipient: &str) -> Option<&Message> {
        self.progress.get(recipient).map(|(message, _)| message)
    }
}

/// A compact one-line description used in pending queues and tests.
pub fn message_line(message: &Message) -> String {
    json!({
        "msg_id": message.msg_id,
        "kind": message.kind,
        "summary": message.summary,
    })
    .to_string()
}

/// Where the audit trail lives, relative to the state directory.
pub fn audit_path(file: &str) -> std::path::PathBuf {
    Path::new(&state_dir()).join("audit").join(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(kind: &str, to: &str, summary: &str) -> Message {
        Message {
            kind: kind.into(),
            from_session_id: "from".into(),
            to_session_id: to.into(),
            summary: summary.into(),
            ..Default::default()
        }
    }

    #[test]
    fn summaries_are_bounded_by_kind() {
        assert_eq!(bound_summary(KIND_RESULT, &"a".repeat(800)).chars().count(), 800);
        let long = bound_summary(KIND_RESULT, &"a".repeat(900));
        assert_eq!(long.chars().count(), SUMMARY_MAX_CHARS);
        assert!(long.ends_with('…'));
        let progress = bound_summary(KIND_PROGRESS, &"b".repeat(500));
        assert_eq!(progress.chars().count(), SHORT_SUMMARY_MAX_CHARS);
        assert_eq!(bound_summary(KIND_CLARIFY, "short"), "short");
    }

    #[test]
    fn duplicate_message_ids_are_dropped() {
        let mut policy = DeliveryPolicy::default();
        let first = policy.accept(message(KIND_RESULT, "personal", "done"), 1_000);
        assert!(!first.duplicate);
        let mut again = message(KIND_RESULT, "personal", "done");
        again.msg_id = first.message.msg_id.clone();
        let second = policy.accept(again, 1_100);
        assert!(second.duplicate);
        assert!(!second.wake);
    }

    #[test]
    fn progress_merges_inside_the_window_and_only_the_latest_stays() {
        let mut policy = DeliveryPolicy::default();
        let first = policy.accept(message(KIND_PROGRESS, "personal", "step 1"), 1_000);
        assert!(!first.wake);
        assert!(first.replaces.is_none());
        let second = policy.accept(message(KIND_PROGRESS, "personal", "step 2"), 5_000);
        assert!(!second.wake);
        assert_eq!(second.replaces.unwrap().summary, "step 1");
        assert_eq!(
            policy.pending_progress("personal").unwrap().summary,
            "step 2"
        );
        // Outside the 30s window the earlier progress is not merged.
        let third = policy.accept(message(KIND_PROGRESS, "personal", "step 3"), 40_000);
        assert!(third.replaces.is_none());
    }

    #[test]
    fn only_terminal_and_question_kinds_wake() {
        for kind in KINDS {
            assert_eq!(
                should_wake_kind(kind),
                matches!(
                    kind,
                    KIND_RESULT | KIND_BLOCKED | KIND_QUESTION | KIND_CLARIFY | KIND_CLARIFY_ANSWER
                ),
                "{kind}"
            );
        }
        let mut policy = DeliveryPolicy::default();
        assert!(policy.accept(message(KIND_QUESTION, "personal", "q"), 1_000).wake);
        assert!(!policy.accept(message(KIND_PROGRESS, "personal", "p"), 2_000).wake);
        assert!(!policy.accept(message(KIND_NOTICE, "personal", "n"), 3_000).wake);
    }

    #[test]
    fn wake_cooldown_daily_cap_and_switch_are_enforced() {
        let mut policy = DeliveryPolicy::new(PolicyConfig {
            wake_cooldown_ms: 60_000,
            daily_wake_limit: 2,
            ..Default::default()
        });
        assert!(policy.accept(message(KIND_RESULT, "personal", "1"), 1_000).wake);
        // Within the cooldown: queued, not woken.
        assert!(!policy.accept(message(KIND_RESULT, "personal", "2"), 30_000).wake);
        // Another recipient is unaffected by the first one's cooldown.
        assert!(policy.accept(message(KIND_RESULT, "lead", "1"), 31_000).wake);
        assert_eq!(policy.wakes_today(), 2);
        // Daily cap reached even after the cooldown.
        assert!(!policy.accept(message(KIND_RESULT, "personal", "3"), 200_000).wake);
        // Next day resets the counter.
        assert!(policy.accept(message(KIND_RESULT, "personal", "4"), 200_000 + DAY_MS).wake);

        let mut quiet = DeliveryPolicy::new(PolicyConfig {
            background_wake: false,
            ..Default::default()
        });
        assert!(!quiet.accept(message(KIND_RESULT, "personal", "x"), 1_000).wake);
        assert_eq!(quiet.wakes_today(), 0);
    }

    #[test]
    fn code_results_require_evidence_and_integrity() {
        let missing = validate_result_evidence("worker", Some("dev"), &json!({"message": "done"}))
            .unwrap_err();
        assert!(missing.starts_with("E_TEST_EVIDENCE_REQUIRED:"), "{missing}");

        let no_integrity = validate_result_evidence(
            "worker",
            Some("dev"),
            &json!({"test_evidence": [{"command": "cargo test", "exit_code": 0}]}),
        )
        .unwrap_err();
        assert!(no_integrity.starts_with("E_TEST_EVIDENCE_REQUIRED:"), "{no_integrity}");

        let no_command = validate_result_evidence(
            "worker",
            Some("dev"),
            &json!({
                "test_evidence": [{"exit_code": 0}],
                "test_integrity": {"no_gaming": true}
            }),
        )
        .unwrap_err();
        assert!(no_command.starts_with("E_TEST_EVIDENCE_REQUIRED:"), "{no_command}");

        let ok = validate_result_evidence(
            "worker",
            Some("dev"),
            &json!({
                "test_evidence": [{"command": "cargo test", "exit_code": 0, "passed": 3}],
                "test_integrity": {"no_gaming": true, "unverified_items": ["manual ui check"]},
                "verification_level": "medium"
            }),
        )
        .unwrap();
        assert_eq!(ok.test_evidence.unwrap()[0].passed, 3);

        // Non-code workers and the Project Lead are not forced to carry it.
        assert!(validate_result_evidence("worker", Some("review"), &json!({"message": "ok"})).is_ok());
        assert!(validate_result_evidence("project", None, &json!({"message": "ok"})).is_ok());
        assert!(validate_result_evidence("worker", None, &json!({"message": "ok"})).is_ok());
    }

    #[test]
    fn gaming_and_unexplained_test_changes_are_rejected() {
        let gaming = validate_result_evidence(
            "worker",
            Some("dev"),
            &json!({
                "test_evidence": [{"command": "cargo test", "exit_code": 0}],
                "test_integrity": {"no_gaming": false}
            }),
        )
        .unwrap_err();
        assert!(gaming.starts_with("E_TEST_INTEGRITY:"), "{gaming}");

        let missing_declaration = validate_result_evidence(
            "worker",
            Some("dev"),
            &json!({
                "test_evidence": [{"command": "cargo test", "exit_code": 0}],
                "test_integrity": {}
            }),
        )
        .unwrap_err();
        assert!(missing_declaration.starts_with("E_TEST_EVIDENCE_REQUIRED:"), "{missing_declaration}");

        let change = validate_result_evidence(
            "worker",
            Some("dev"),
            &json!({
                "test_evidence": [{"command": "cargo test", "exit_code": 0}],
                "test_integrity": {"no_gaming": true},
                "test_changes": [{"files": ["a.rs"], "assertions_changed": true}]
            }),
        )
        .unwrap_err();
        assert!(change.starts_with("E_TEST_INTEGRITY:"), "{change}");

        let no_flag = validate_result_evidence(
            "worker",
            Some("dev"),
            &json!({
                "test_evidence": [{"command": "cargo test", "exit_code": 0}],
                "test_integrity": {"no_gaming": true},
                "test_changes": [{"files": ["a.rs"], "reason": "new case", "spec_ref": "AC1"}]
            }),
        )
        .unwrap_err();
        assert!(no_flag.starts_with("E_TEST_INTEGRITY:"), "{no_flag}");

        let skipped = validate_result_evidence(
            "worker",
            Some("dev"),
            &json!({
                "test_evidence": [{"command": "cargo test", "exit_code": 0, "skipped": 2}],
                "test_integrity": {"no_gaming": true}
            }),
        )
        .unwrap_err();
        assert!(skipped.starts_with("E_TEST_INTEGRITY:"), "{skipped}");

        let declared = validate_result_evidence(
            "worker",
            Some("dev"),
            &json!({
                "test_evidence": [{"command": "cargo test", "exit_code": 0, "skipped": 2}],
                "test_integrity": {"no_gaming": true, "skipped_tests_reason": "platform"},
                "test_changes": [{
                    "files": ["a.rs"], "reason": "cover the new branch",
                    "spec_ref": "AC1", "assertions_changed": true, "coverage_preserved": true
                }]
            }),
        )
        .unwrap();
        assert_eq!(declared.test_changes.unwrap().len(), 1);
    }

    #[test]
    fn high_risk_results_need_acceptance_mapping_and_independent_verification() {
        let base = json!({
            "test_evidence": [{"command": "cargo test", "exit_code": 0}],
            "test_integrity": {"no_gaming": true},
            "verification_level": "high"
        });
        let no_acceptance = validate_result_evidence("worker", Some("dev"), &base).unwrap_err();
        assert!(no_acceptance.starts_with("E_TEST_EVIDENCE_REQUIRED:"), "{no_acceptance}");

        let mut with_acceptance = base.clone();
        with_acceptance["acceptance_evidence"] = json!([{
            "criterion_id": "AC1", "result": "pass", "evidence_type": "integration",
            "evidence": "tests/rpc.rs::cross_project"
        }]);
        let no_verifier =
            validate_result_evidence("worker", Some("dev"), &with_acceptance).unwrap_err();
        assert!(no_verifier.starts_with("E_TEST_INTEGRITY:"), "{no_verifier}");

        let mut bad_type = with_acceptance.clone();
        bad_type["acceptance_evidence"][0]["evidence_type"] = json!("vibes");
        let error = validate_result_evidence("worker", Some("dev"), &bad_type).unwrap_err();
        assert!(error.starts_with("E_TEST_EVIDENCE_REQUIRED:"), "{error}");

        let mut verified = with_acceptance.clone();
        verified["independent_verification"] = json!({
            "by_worker_function": "verify", "worker_id": "w2", "result": "pass", "refs": ["logs/verify.txt"]
        });
        assert!(validate_result_evidence("worker", Some("dev"), &verified).is_ok());

        let mut exempt = with_acceptance.clone();
        exempt["verification_exemption"] = json!("no second worker in this environment");
        assert!(validate_result_evidence("worker", Some("dev"), &exempt).is_ok());
    }

    #[test]
    fn audit_lines_roll_over_and_never_grow_without_bound() {
        let directory = tempfile::tempdir().unwrap();
        let entry = json!({"decision": "deny", "reason": "no grant"});
        for _ in 0..5 {
            append_audit_line_at(directory.path(), "audit.jsonl", &entry, 10_000, 3);
        }
        let text = fs::read_to_string(directory.path().join("audit.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 3);
        assert!(text
            .lines()
            .all(|line| serde_json::from_str::<Value>(line).is_ok()));
        // A tiny byte budget keeps the newest line only.
        append_audit_line_at(directory.path(), "small.jsonl", &entry, 5, 10);
        let text = fs::read_to_string(directory.path().join("small.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 1);
    }

    #[test]
    fn report_params_become_a_message() {
        let message = message_from_report(
            "child",
            "parent",
            Some("proj-1".into()),
            &json!({
                "kind": "result",
                "message": "done",
                "needs_user": true,
                "question_id": "q-1",
                "verification_level": "low",
                "test_evidence": [{"command": "cargo test", "exit_code": 0}],
                "test_integrity": {"no_gaming": true}
            }),
        )
        .unwrap();
        assert_eq!(message.kind, KIND_RESULT);
        assert_eq!(message.summary, "done");
        assert_eq!(message.needs_user, Some(true));
        assert_eq!(message.project_id.as_deref(), Some("proj-1"));
        assert_eq!(message.test_evidence.as_ref().unwrap().len(), 1);
        assert!(message_from_report("child", "parent", None, &json!({"kind": "bogus"})).is_err());
    }
}
