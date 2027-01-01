//! Question records and the clarify / ask_user state machine.
//!
//! A Project Lead's question or block becomes a `QuestionRecord` here. The
//! Bridge — not the model — enforces the rules: at most 3 clarify rounds, at
//! most 4 questions and 400 characters per round, a 600-character card with at
//! most 3 options, and `waiting_user` only through `ask_user` or a user reply.

use super::projects::new_id;
use super::subagents::state_dir;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const CLARIFY_ROUND_MAX: u32 = 3;
pub const CLARIFY_TIMEOUT_MIN: u32 = 5;
pub const CLARIFY_TIMEOUT_MAX: u32 = 240;
pub const CLARIFY_TIMEOUT_DEFAULT_MIN: u32 = 30;
pub const CLARIFY_MAX_QUESTIONS: usize = 4;
pub const CLARIFY_MAX_CHARS: usize = 400;
pub const CARD_MAX_CHARS: usize = 600;
pub const CARD_MAX_OPTIONS: usize = 3;
/// One project keeps one open question for a day; the same topic merges.
pub const QUESTION_MERGE_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

pub const STATE_OPEN: &str = "open";
pub const STATE_CLARIFYING: &str = "clarifying";
pub const STATE_AWAITING_USER: &str = "awaiting_user";
pub const STATE_ANSWERED: &str = "answered";
pub const STATE_CLOSED: &str = "closed";
pub const STATE_TIMED_OUT: &str = "timed_out";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct QuestionOption {
    pub label: String,
    pub meaning: String,
    pub pros: String,
    pub cons: String,
    pub reversible: bool,
    pub impact: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct QuestionRecord {
    pub question_id: String,
    pub project_id: String,
    pub source_msg_id: String,
    /// `open`, `clarifying`, `awaiting_user`, `answered`, `closed`, or `timed_out`.
    pub state: String,
    pub round: u32,
    pub needs_user: bool,
    pub background: String,
    pub question: String,
    pub options: Vec<QuestionOption>,
    pub recommendation: String,
    pub analysis: String,
    pub basis: String,
    pub answer: String,
    /// `personal` or `user`.
    pub source: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub expires_at_ms: i64,
}

impl QuestionRecord {
    pub fn is_open(&self) -> bool {
        matches!(
            self.state.as_str(),
            STATE_OPEN | STATE_CLARIFYING | STATE_AWAITING_USER
        )
    }

    /// Still waiting for Personal to decide (not for the person).
    pub fn needs_personal(&self) -> bool {
        matches!(self.state.as_str(), STATE_OPEN | STATE_CLARIFYING)
    }

    pub fn summary(&self) -> Value {
        json!({
            "question_id": self.question_id,
            "project_id": self.project_id,
            "state": self.state,
            "round": self.round,
            "needs_user": self.needs_user,
            "question": self.question,
            "answer": self.answer,
            "source": self.source,
            "updated_at_ms": self.updated_at_ms,
        })
    }
}

/// One question Personal asks back before deciding.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ClarifyQuestion {
    pub q: String,
    pub why: String,
    pub impact: String,
    pub expected: Option<String>,
}

fn normalize_topic(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

/// Parse and bound `clarify` questions: at most 4, each naming why and impact,
/// and 400 characters across the whole round.
pub fn parse_clarify_questions(params: &Value) -> Result<Vec<ClarifyQuestion>, String> {
    let raw = params
        .get("questions")
        .and_then(Value::as_array)
        .ok_or_else(|| "E_LIMIT: clarify needs a questions array".to_string())?;
    if raw.is_empty() {
        return Err("E_LIMIT: clarify needs at least one question".into());
    }
    if raw.len() > CLARIFY_MAX_QUESTIONS {
        return Err(format!(
            "E_LIMIT: clarify supports at most {CLARIFY_MAX_QUESTIONS} questions per round"
        ));
    }
    let mut questions = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        let text = |key: &str| -> Result<String, String> {
            item.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .ok_or_else(|| {
                    format!(
                        "E_LIMIT: clarify question {} is missing {key}",
                        index + 1
                    )
                })
        };
        let q = text("q")?;
        let why = text("why")?;
        let impact = text("impact")?;
        let expected = item
            .get("expected")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        questions.push(ClarifyQuestion {
            q,
            why,
            impact,
            expected,
        });
    }
    let total: usize = questions
        .iter()
        .map(|question| {
            char_count(&question.q)
                + char_count(&question.why)
                + char_count(&question.impact)
                + question.expected.as_deref().map(char_count).unwrap_or(0)
        })
        .sum();
    if total > CLARIFY_MAX_CHARS {
        return Err(format!(
            "E_LIMIT: clarify text is {total} characters (max {CLARIFY_MAX_CHARS})"
        ));
    }
    Ok(questions)
}

/// Parse `options` for a question card or report: at most 3 options.
pub fn parse_options(params: &Value) -> Result<Vec<QuestionOption>, String> {
    let Some(raw) = params.get("options").filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let Some(items) = raw.as_array() else {
        return Err("E_LIMIT: options must be an array".into());
    };
    if items.len() > CARD_MAX_OPTIONS {
        return Err(format!(
            "E_LIMIT: at most {CARD_MAX_OPTIONS} options are allowed"
        ));
    }
    let mut options = Vec::with_capacity(items.len());
    for item in items {
        let field = |key: &str| {
            item.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_string()
        };
        let label = field("label");
        if label.is_empty() {
            return Err("E_LIMIT: every option needs a label".into());
        }
        options.push(QuestionOption {
            label,
            meaning: field("meaning"),
            pros: field("pros"),
            cons: field("cons"),
            reversible: item
                .get("reversible")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            impact: field("impact"),
        });
    }
    Ok(options)
}

/// Bound an `ask_user` card: 600 characters over background, question,
/// recommendation and options.
pub fn validate_card(
    background: &str,
    question: &str,
    recommendation: &str,
    options: &[QuestionOption],
) -> Result<(), String> {
    let total = char_count(background)
        + char_count(question)
        + char_count(recommendation)
        + options
            .iter()
            .map(|option| {
                char_count(&option.label)
                    + char_count(&option.meaning)
                    + char_count(&option.pros)
                    + char_count(&option.cons)
            })
            .sum::<usize>();
    if total > CARD_MAX_CHARS {
        return Err(format!(
            "E_LIMIT: question card is {total} characters (max {CARD_MAX_CHARS})"
        ));
    }
    Ok(())
}

/// The question store under `<state>/questions/`. The Bridge is its only writer.
pub struct QuestionStore {
    directory: PathBuf,
    entries: Mutex<HashMap<String, QuestionRecord>>,
    reminded: Mutex<std::collections::HashSet<String>>,
}

impl Default for QuestionStore {
    fn default() -> Self {
        Self::with_directory(state_dir().join("questions"))
    }
}

impl QuestionStore {
    pub fn with_directory(directory: PathBuf) -> Self {
        Self {
            directory,
            entries: Mutex::new(HashMap::new()),
            reminded: Mutex::new(std::collections::HashSet::new()),
        }
    }

    fn path_for(&self, question_id: &str) -> PathBuf {
        self.directory.join(format!("{}.json", question_id))
    }

    pub fn get(&self, question_id: &str) -> Option<QuestionRecord> {
        if let Some(record) = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(question_id)
            .cloned()
        {
            return Some(record);
        }
        let text = fs::read_to_string(self.path_for(question_id)).ok()?;
        let record: QuestionRecord = serde_json::from_str(&text).ok()?;
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(question_id.to_string(), record.clone());
        Some(record)
    }

    pub fn put(&self, record: QuestionRecord) {
        if let Ok(text) = serde_json::to_string_pretty(&record) {
            if fs::create_dir_all(&self.directory).is_ok() {
                let path = self.path_for(&record.question_id);
                let temporary = path.with_extension("json.tmp");
                if fs::write(&temporary, text).is_ok() {
                    let _ = fs::rename(&temporary, &path);
                }
            }
        }
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(record.question_id.clone(), record);
    }

    pub fn list(&self) -> Vec<QuestionRecord> {
        let mut records: HashMap<String, QuestionRecord> = HashMap::new();
        if let Ok(entries) = fs::read_dir(&self.directory) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|value| value.to_str()) != Some("json") {
                    continue;
                }
                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                let Ok(record) = serde_json::from_str::<QuestionRecord>(&text) else {
                    continue;
                };
                records.insert(record.question_id.clone(), record);
            }
        }
        for (id, record) in self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
        {
            records.insert(id.clone(), record.clone());
        }
        let mut list: Vec<QuestionRecord> = records.into_values().collect();
        list.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.question_id.cmp(&b.question_id))
        });
        list
    }

    /// The open question in this project that the same topic should merge into.
    pub fn find_mergeable(&self, project_id: &str, question: &str, now: i64) -> Option<QuestionRecord> {
        let topic = normalize_topic(question);
        self.list().into_iter().find(|record| {
            record.project_id == project_id
                && record.is_open()
                && record.state != STATE_AWAITING_USER
                && now.saturating_sub(record.created_at_ms) <= QUESTION_MERGE_WINDOW_MS
                && normalize_topic(&record.question) == topic
        })
    }

    /// Record a Project Lead's question. A repeat of the same topic in the same
    /// project within 24h merges into the existing record instead of opening a
    /// second one. `needs_user` is only a suggestion; the record stays `open`.
    #[allow(clippy::too_many_arguments)]
    pub fn record_question(
        &self,
        project_id: &str,
        source_msg_id: &str,
        question: &str,
        background: &str,
        options: Vec<QuestionOption>,
        recommendation: &str,
        needs_user: bool,
        now: i64,
    ) -> QuestionRecord {
        if let Some(mut existing) = self.find_mergeable(project_id, question, now) {
            if !background.trim().is_empty() && !existing.background.contains(background.trim()) {
                if existing.background.is_empty() {
                    existing.background = background.trim().to_string();
                } else {
                    existing.background.push('\n');
                    existing.background.push_str(background.trim());
                }
            }
            if existing.options.is_empty() && !options.is_empty() {
                existing.options = options;
            }
            if existing.recommendation.is_empty() && !recommendation.trim().is_empty() {
                existing.recommendation = recommendation.trim().to_string();
            }
            existing.needs_user |= needs_user;
            existing.updated_at_ms = now;
            self.put(existing.clone());
            return existing;
        }
        let record = QuestionRecord {
            question_id: new_id("q"),
            project_id: project_id.to_string(),
            source_msg_id: source_msg_id.to_string(),
            state: STATE_OPEN.to_string(),
            round: 0,
            needs_user,
            background: background.trim().to_string(),
            question: question.trim().to_string(),
            options,
            recommendation: recommendation.trim().to_string(),
            analysis: String::new(),
            basis: String::new(),
            answer: String::new(),
            source: String::new(),
            created_at_ms: now,
            updated_at_ms: now,
            expires_at_ms: 0,
        };
        self.put(record.clone());
        record
    }

    /// Count one Personal -> Project clarify round, using the contract default.
    pub fn begin_clarify(&self, question_id: &str, now: i64) -> Result<(QuestionRecord, u32), String> {
        self.begin_clarify_with_limit(question_id, now, CLARIFY_ROUND_MAX)
    }

    /// Count one clarify round up to the configured limit (clamped 1..=3).
    pub fn begin_clarify_with_limit(
        &self,
        question_id: &str,
        now: i64,
        max_rounds: u32,
    ) -> Result<(QuestionRecord, u32), String> {
        let max_rounds = max_rounds.clamp(1, CLARIFY_ROUND_MAX);
        let mut record = self
            .get(question_id)
            .ok_or_else(|| format!("E_LIMIT: unknown question {question_id}"))?;
        if matches!(record.state.as_str(), STATE_ANSWERED | STATE_CLOSED | STATE_TIMED_OUT) {
            return Err(format!(
                "E_LIMIT: question {question_id} is already {}",
                record.state
            ));
        }
        if record.round >= max_rounds {
            return Err(format!(
                "E_LIMIT: question {question_id} already used {max_rounds} clarify rounds"
            ));
        }
        record.round += 1;
        record.state = STATE_CLARIFYING.to_string();
        record.updated_at_ms = now;
        self.put(record.clone());
        Ok((record.clone(), record.round))
    }

    /// Set (or refresh) the question deadline from the configured timeout.
    pub fn set_timeout(
        &self,
        question_id: &str,
        timeout_min: u32,
        now: i64,
    ) -> Option<QuestionRecord> {
        let mut record = self.get(question_id)?;
        let timeout_min = timeout_min.clamp(CLARIFY_TIMEOUT_MIN, CLARIFY_TIMEOUT_MAX);
        record.expires_at_ms = now.saturating_add(i64::from(timeout_min) * 60_000);
        self.put(record.clone());
        Some(record)
    }

    /// Only `ask_user` may move a question to `awaiting_user`; a Project Lead's
    /// `needs_user` hint never does.
    pub fn mark_awaiting_user(
        &self,
        question_id: &str,
        background: &str,
        question: &str,
        options: Vec<QuestionOption>,
        recommendation: &str,
        now: i64,
    ) -> Result<QuestionRecord, String> {
        let mut record = self
            .get(question_id)
            .ok_or_else(|| format!("E_LIMIT: unknown question {question_id}"))?;
        if !record.is_open() {
            return Err(format!(
                "E_LIMIT: question {question_id} is already {}",
                record.state
            ));
        }
        if !background.trim().is_empty() {
            record.background = background.trim().to_string();
        }
        if !question.trim().is_empty() {
            record.question = question.trim().to_string();
        }
        if !options.is_empty() {
            record.options = options;
        }
        if !recommendation.trim().is_empty() {
            record.recommendation = recommendation.trim().to_string();
        }
        record.state = STATE_AWAITING_USER.to_string();
        record.needs_user = true;
        record.updated_at_ms = now;
        self.put(record.clone());
        Ok(record)
    }

    /// Record the answer. `source` is `personal` (Personal answered) or `user`.
    pub fn answer(
        &self,
        question_id: &str,
        answer: &str,
        source: &str,
        basis: Option<&str>,
        now: i64,
    ) -> Result<QuestionRecord, String> {
        let mut record = self
            .get(question_id)
            .ok_or_else(|| format!("E_LIMIT: unknown question {question_id}"))?;
        if matches!(record.state.as_str(), STATE_CLOSED | STATE_TIMED_OUT) {
            return Err(format!(
                "E_LIMIT: question {question_id} is already {}",
                record.state
            ));
        }
        record.answer = answer.trim().to_string();
        record.source = match source {
            "user" => "user".into(),
            _ => "personal".into(),
        };
        if let Some(basis) = basis.map(str::trim).filter(|basis| !basis.is_empty()) {
            record.basis = basis.to_string();
        }
        record.state = STATE_ANSWERED.to_string();
        record.updated_at_ms = now;
        self.put(record.clone());
        Ok(record)
    }

    pub fn close(&self, question_id: &str, now: i64) -> Option<QuestionRecord> {
        let mut record = self.get(question_id)?;
        record.state = STATE_CLOSED.to_string();
        record.updated_at_ms = now;
        self.put(record.clone());
        Some(record)
    }

    /// Mark questions past their deadline as `timed_out`.
    pub fn expire_stale(&self, now: i64) -> Vec<QuestionRecord> {
        let mut expired = Vec::new();
        for mut record in self.list() {
            if record.is_open() && record.expires_at_ms > 0 && now >= record.expires_at_ms {
                record.state = STATE_TIMED_OUT.to_string();
                record.updated_at_ms = now;
                self.put(record.clone());
                expired.push(record);
            }
        }
        expired
    }

    /// Questions still waiting on Personal, each returned once for the
    /// settle-time reminder.
    pub fn take_unreminded(&self) -> Vec<QuestionRecord> {
        let mut reminded = self
            .reminded
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut fresh = Vec::new();
        for record in self.list() {
            if record.needs_personal() && !reminded.contains(&record.question_id) {
                reminded.insert(record.question_id.clone());
                fresh.push(record);
            }
        }
        fresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, QuestionStore) {
        let directory = tempfile::tempdir().unwrap();
        let store = QuestionStore::with_directory(directory.path().join("questions"));
        (directory, store)
    }

    #[test]
    fn records_persist_and_state_machine_is_enforced() {
        let (directory, store) = store();
        let record = store.record_question(
            "proj-1",
            "msg-1",
            "Which login flow?",
            "background",
            vec![QuestionOption {
                label: "A".into(),
                ..Default::default()
            }],
            "A",
            true,
            1000,
        );
        assert_eq!(record.state, STATE_OPEN);
        assert!(record.needs_user);
        let reopened = QuestionStore::with_directory(directory.path().join("questions"));
        assert_eq!(reopened.get(&record.question_id).unwrap().question, "Which login flow?");

        // needs_user alone never reaches awaiting_user.
        assert_eq!(store.get(&record.question_id).unwrap().state, STATE_OPEN);
        let awaiting = store
            .mark_awaiting_user(&record.question_id, "", "", vec![], "", 1100)
            .unwrap();
        assert_eq!(awaiting.state, STATE_AWAITING_USER);

        let answered = store
            .answer(&record.question_id, "A", "user", Some("memory:1"), 1200)
            .unwrap();
        assert_eq!(answered.state, STATE_ANSWERED);
        assert_eq!(answered.source, "user");
        assert_eq!(answered.basis, "memory:1");
        let closed = store.close(&record.question_id, 1300).unwrap();
        assert_eq!(closed.state, STATE_CLOSED);
        assert!(store.answer(&record.question_id, "B", "personal", None, 1400).is_err());
    }

    #[test]
    fn clarify_rounds_are_capped_at_three() {
        let (_directory, store) = store();
        let record = store.record_question("proj-1", "msg-1", "q", "", vec![], "", false, 1);
        for round in 1..=CLARIFY_ROUND_MAX {
            let (_, counted) = store.begin_clarify(&record.question_id, 10 + round as i64).unwrap();
            assert_eq!(counted, round);
        }
        let error = store.begin_clarify(&record.question_id, 99).unwrap_err();
        assert!(error.starts_with("E_LIMIT:"), "{error}");
        assert!(error.contains("clarify rounds"), "{error}");
        assert_eq!(store.get(&record.question_id).unwrap().round, CLARIFY_ROUND_MAX);
    }

    #[test]
    fn same_topic_merges_within_a_day_and_opens_again_after() {
        let (_directory, store) = store();
        let first = store.record_question("proj-1", "msg-1", "Which DB?", "b1", vec![], "", false, 1_000);
        let merged = store.record_question(
            "proj-1",
            "msg-2",
            "  which   db? ",
            "b2",
            vec![QuestionOption {
                label: "A".into(),
                ..Default::default()
            }],
            "rec",
            true,
            2_000,
        );
        assert_eq!(merged.question_id, first.question_id);
        assert_eq!(merged.options.len(), 1);
        assert!(merged.background.contains("b1") && merged.background.contains("b2"));
        assert!(merged.needs_user);

        // A different project or topic never merges.
        let other_project = store.record_question("proj-2", "msg-3", "Which DB?", "", vec![], "", false, 2_000);
        assert_ne!(other_project.question_id, first.question_id);
        let other_topic = store.record_question("proj-1", "msg-4", "Which cache?", "", vec![], "", false, 2_000);
        assert_ne!(other_topic.question_id, first.question_id);

        // After the 24h window the same topic opens a new question.
        let later = store.record_question(
            "proj-1",
            "msg-5",
            "Which DB?",
            "",
            vec![],
            "",
            false,
            1_000 + QUESTION_MERGE_WINDOW_MS + 1,
        );
        assert_ne!(later.question_id, first.question_id);
    }

    #[test]
    fn clarify_input_is_bounded() {
        let ok = parse_clarify_questions(&json!({"questions": [
            {"q": "which?", "why": "scope", "impact": "tests"}
        ]}))
        .unwrap();
        assert_eq!(ok.len(), 1);
        let too_many = parse_clarify_questions(&json!({"questions": [
            {"q": "a", "why": "b", "impact": "c"},
            {"q": "a", "why": "b", "impact": "c"},
            {"q": "a", "why": "b", "impact": "c"},
            {"q": "a", "why": "b", "impact": "c"},
            {"q": "a", "why": "b", "impact": "c"}
        ]}))
        .unwrap_err();
        assert!(too_many.contains("at most 4"), "{too_many}");
        let missing = parse_clarify_questions(&json!({"questions": [{"q": "a"}]})).unwrap_err();
        assert!(missing.contains("why"), "{missing}");
        let long = parse_clarify_questions(&json!({"questions": [
            {"q": "x".repeat(200), "why": "y".repeat(200), "impact": "z"}
        ]}))
        .unwrap_err();
        assert!(long.contains("max 400"), "{long}");
    }

    #[test]
    fn question_cards_are_bounded() {
        assert!(validate_card("bg", "q", "rec", &[]).is_ok());
        let error = validate_card(&"b".repeat(500), &"q".repeat(200), "", &[]).unwrap_err();
        assert!(error.contains("max 600"), "{error}");
        let options = parse_options(&json!({"options": [
            {"label": "A", "meaning": "m"},
            {"label": "B"},
            {"label": "C"},
            {"label": "D"}
        ]}))
        .unwrap_err();
        assert!(options.contains("at most 3"), "{options}");
        assert!(parse_options(&json!({"options": [{"meaning": "no label"}]})).is_err());
        assert_eq!(
            parse_options(&json!({"options": [{"label": "A"}]}))
                .unwrap()
                .len(),
            1
        );
        assert!(parse_options(&Value::Null).unwrap().is_empty());
    }

    #[test]
    fn stale_questions_time_out_and_reminders_fire_once() {
        let (_directory, store) = store();
        let record = store.record_question("proj-1", "msg-1", "q", "", vec![], "", false, 100);
        assert_eq!(store.take_unreminded().len(), 1);
        assert!(store.take_unreminded().is_empty());

        let mut stored = store.get(&record.question_id).unwrap();
        stored.expires_at_ms = 500;
        store.put(stored);
        assert!(store.expire_stale(400).is_empty());
        let expired = store.expire_stale(500);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].state, STATE_TIMED_OUT);
        assert!(store.begin_clarify(&record.question_id, 600).is_err());
    }

    #[test]
    fn configured_clarify_rounds_and_timeout_are_enforced() {
        let (_directory, store) = store();
        let record = store.record_question("proj-1", "msg-1", "q", "", vec![], "", false, 1_000);
        let timed = store.set_timeout(&record.question_id, 5, 1_000).unwrap();
        assert_eq!(timed.expires_at_ms, 1_000 + 5 * 60_000);
        assert_eq!(store.get(&record.question_id).unwrap().expires_at_ms, timed.expires_at_ms);

        store.begin_clarify_with_limit(&record.question_id, 1_100, 1).unwrap();
        let error = store.begin_clarify_with_limit(&record.question_id, 1_200, 1).unwrap_err();
        assert!(error.contains("1 clarify rounds"), "{error}");
        assert!(store.begin_clarify_with_limit(&record.question_id, 1_300, 0).is_err());
        assert!(store.begin_clarify_with_limit(&record.question_id, 1_300, 99).is_ok());
    }
}
