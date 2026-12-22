//! What is told of a review as it runs, outside its own row: a line in the
//! server's log when it starts and when it ends, with its stages' times and
//! what it used, and the server's counters (decision 0044). Ids, counts and
//! words of ours only: why a review failed can quote a model or GitHub, so
//! the whole sentence is on its page and only its kind in the log.

use super::db;
use crate::pipeline::{RunResult, Stage};
use crate::platform::log::{self, Line, Reason, Why};
use crate::platform::usage::Usage;
use crate::server::counters::Counters;
use crate::shared::types::{Review, Status};
use std::collections::BTreeMap;
use std::time::Instant;
use uuid::Uuid;

/// A review that has started.
pub struct Began {
    id: Uuid,
    repository: Option<String>,
    pull: Option<u64>,
    at: Instant,
}

/// How it ended.
pub struct End {
    outcome: &'static str,
    why: Option<Why>,
    review: Option<Review>,
    usage: Option<Usage>,
}

const STAGES: [Stage; 9] = [Stage::Fetching, Stage::Splitting, Stage::Indexing, Stage::Dependencies, Stage::Reviewing, Stage::Checking, Stage::Learnings, Stage::Summary, Stage::Reporting];

pub fn began(row: &db::ReviewRow) -> Began {
    let (request, trigger) = (&row.request.0, row.trigger.as_str());
    let b = Began { id: row.id, repository: request.pull_repo.clone(), pull: request.pull_number, at: Instant::now() };
    b.on(log::info("review.started", "a review started")).one_of("trigger", trigger, &["manual", "auto"]).write();
    b
}

impl Began {
    fn on(&self, line: Line) -> Line {
        let line = line.review(self.id);
        match (&self.repository, self.pull) {
            (Some(name), Some(number)) => line.repository(name).pull(number),
            _ => line,
        }
    }

    pub fn done(&self, run: &RunResult) -> End {
        let outcome = match run.review.status {
            Status::Complete => "complete",
            Status::Incomplete => "incomplete",
            Status::NothingToReview => "nothing_to_review",
        };
        End { outcome, why: None, review: Some(run.review.clone()), usage: Some(run.usage.clone()) }
    }

    pub fn failed(&self, usage: Option<&Usage>, why: impl Reason) -> End {
        End { outcome: "failed", why: Some(why.why()), review: None, usage: usage.cloned() }
    }

    /// It ended: once for each, also when that could not be saved.
    pub fn ended(&self, counters: &Counters, end: End) {
        let secs = end.usage.as_ref().map(|u| u.run_secs).filter(|s| *s > 0.0).unwrap_or_else(|| self.at.elapsed().as_secs_f64());
        counters.review(end.outcome, secs, self.repository.as_deref(), end.review.as_ref());
        if let Some(u) = &end.usage {
            counters.used(u);
        }
        let mut line = match end.outcome {
            "failed" => log::error("review.failed", "a review failed: its page has the whole sentence"),
            _ => log::info("review.finished", "a review finished"),
        };
        line = self.on(line).word("status", end.outcome).secs(secs);
        if let Some(why) = &end.why {
            line = line.reason(why);
        }
        if let Some(r) = &end.review {
            line = line.count("findings", r.findings.len() as u64);
        }
        if let Some(u) = &end.usage {
            let (chat, decision) = (u.total(), u.classifier_total());
            let stages: BTreeMap<&'static str, f64> = STAGES.iter().filter_map(|s| Some((s.name(), *u.stages.get(s.name())?))).collect();
            line = line
                .seconds("stages", stages)
                .count("requests", chat.calls + decision.calls)
                .count("no_answer", chat.failed_calls + decision.failed_calls)
                .count("input_tokens", chat.prompt_tokens + decision.prompt_tokens)
                .count("output_tokens", chat.completion_tokens + decision.completion_tokens);
        }
        line.write();
    }

    /// Put back in the queue: not an end, but its calls were made.
    pub fn put_back(&self, counters: &Counters, usage: &Usage) {
        counters.used(usage);
    }
}
