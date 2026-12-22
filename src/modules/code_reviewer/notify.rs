//! What the code reviewer tells the event bus, right after each change is
//! written, so a listener that refetches on an event sees the new state.
//! Notifications only: ids, counts, a stage, a headline; never a review's
//! findings, an error's text, a diff, guidelines or a token (a client that
//! wants the error refetches the review, where the stored sentence is).
//! Publishing never changes what a review does: it is called after the
//! write, ignores whether anyone listens, and a failed count is skipped.
//! The kinds and their payloads are listed in docs/api.md ("Events").

use super::db;
use super::model::{Progress, StoredRequest};
use crate::platform::log;
use crate::server::events::Events;
use crate::shared::types::Review;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// `follows`: the earlier review a follow-up follows (null for a first review).
fn pull_of(stored: &StoredRequest) -> Value {
    match (&stored.pull_repo, stored.pull_number) {
        (Some(repo), Some(number)) => json!({ "repo": repo, "number": number }),
        _ => Value::Null,
    }
}

pub fn queued(id: Uuid, stored: &StoredRequest, trigger: &str, queued_ahead: i64, follows: Option<Uuid>) -> Value {
    json!({ "id": id, "pull": pull_of(stored), "trigger": trigger, "queued_ahead": queued_ahead, "follows": follows })
}

pub fn id(id: Uuid) -> Value {
    json!({ "id": id })
}

pub fn stage(id: Uuid, stage: &str) -> Value {
    json!({ "id": id, "stage": stage })
}

pub fn progress(id: Uuid, p: &Progress) -> Value {
    json!({ "id": id, "batches_done": p.batches_done, "batches_total": p.batches_total, "checks_done": p.checks_done, "checks_total": p.checks_total })
}

/// `pull`: the pull request reviewed (`{repo, number}`), else null, so a
/// listener can tell whether a follow-up concerns what it shows.
pub fn finished(id: Uuid, stored: &StoredRequest, review: &Review, posted_url: Option<&str>) -> Value {
    // A follow-up's counts: new, already reported, earlier lines changed.
    let counts = review.follow_up.as_ref().map(|u| super::model::follow_up_counts(u, &review.findings));
    json!({ "id": id, "pull": pull_of(stored), "status": "done", "headline": review.headline(), "findings": review.findings.len(), "posted_url": posted_url, "follow_up_counts": counts })
}

pub fn failed(id: Uuid) -> Value {
    json!({ "id": id })
}

pub fn posted(id: Uuid, url: &str) -> Value {
    json!({ "id": id, "posted_url": url })
}

pub fn post_failed(id: Uuid) -> Value {
    json!({ "id": id })
}

pub fn queue(running: i64, queued: i64, limit: i32) -> Value {
    json!({ "running": running, "queued": queued, "max_concurrent_reviews": limit })
}

/// `limits.changed`: a new reading of the subscription's limits, a window
/// that reset, or a wait that began or ended.
pub fn limits(provider: &str) -> Value {
    json!({ "provider": provider })
}

pub fn repository(id: Uuid) -> Value {
    json!({ "id": id })
}

pub fn pulls(repository_id: Uuid) -> Value {
    json!({ "repository_id": repository_id })
}

pub fn settings(limit: i32, vulnerability_sources: &[String]) -> Value {
    json!({ "max_concurrent_reviews": limit, "vulnerability_sources": vulnerability_sources })
}

/// `webhooks.changed`: signed deliveries arrived or were dealt with.
pub fn webhooks(outcome: &str) -> Value {
    json!({ "outcome": outcome })
}

/// `calibration.changed`: a calibration run's status changed (`what`:
/// `run`), a point of a run was relabelled (`labels`), or the decision
/// model's lines were saved or put back to the default (`lines`, with no
/// run id). Ids and a status only.
pub fn calibration(id: Option<Uuid>, status: Option<&str>, what: &str) -> Value {
    json!({ "id": id, "status": status, "what": what })
}

/// `reply.changed`: a reply to one of a review's comments was seen, answered,
/// drafted, dropped or left.
pub fn reply(review_id: Uuid, id: Uuid, finding_id: &str, status: &str) -> Value {
    json!({ "id": id, "review_id": review_id, "finding_id": finding_id, "status": status })
}

/// `finding.withdrawn`: the model withdrew a finding, or a person confirmed
/// it; the review is the one that first reported it.
pub fn withdrawn(review_id: Uuid, finding_id: &str, confirmed: bool) -> Value {
    json!({ "review_id": review_id, "finding_id": finding_id, "confirmed": confirmed })
}

/// `queue.changed` with the counts now (the settings query). A failed
/// count publishes nothing: the next change will.
pub async fn queue_changed(pool: &PgPool, events: &Events) {
    match db::settings(pool).await {
        Ok((limit, running, queued)) => events.publish("queue.changed", queue(running, queued, limit)),
        Err(e) => log::warn("queue.count_failed", "counting the queue for its event failed").reason(e).write(),
    }
}

/// `review.queued` alone, with how many wait before it (`held`: the
/// poller's reviews wait for the subscription's limit).
pub async fn queued_only(pool: &PgPool, events: &Events, id: Uuid, stored: &StoredRequest, trigger: &str, follows: Option<Uuid>, held: bool) {
    let ahead = db::queued_ahead(pool, id, held).await.unwrap_or(0);
    events.publish("review.queued", queued(id, stored, trigger, ahead, follows));
}

/// `review.queued` (with how many wait before it), then `queue.changed`.
pub async fn review_queued(pool: &PgPool, events: &Events, id: Uuid, stored: &StoredRequest, trigger: &str, follows: Option<Uuid>, held: bool) {
    queued_only(pool, events, id, stored, trigger, follows, held).await;
    queue_changed(pool, events).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(v: &Value) -> Vec<&str> {
        let mut k: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        k.sort();
        k
    }

    #[test]
    fn each_payload_has_exactly_the_documented_keys() {
        let id = Uuid::nil();
        let pull = StoredRequest { pull_repo: Some("o/n".into()), pull_number: Some(12), guidelines: Some("SECRET GUIDELINES".into()), ..StoredRequest::default() };
        let q = queued(id, &pull, "auto", 2, Some(id));
        assert_eq!(keys(&q), ["follows", "id", "pull", "queued_ahead", "trigger"]);
        assert_eq!(q["pull"], json!({"repo": "o/n", "number": 12}));
        assert!(!q.to_string().contains("SECRET"), "the guidelines never travel: {q}");
        let pasted = StoredRequest { diff_file: Some("x.diff".into()), ..StoredRequest::default() };
        assert_eq!(queued(id, &pasted, "manual", 0, None)["pull"], Value::Null);
        assert_eq!(keys(&stage(id, "reviewing")), ["id", "stage"]);
        assert_eq!(keys(&progress(id, &Progress::default())), ["batches_done", "batches_total", "checks_done", "checks_total", "id"]);
        assert_eq!(keys(&failed(id)), ["id"]);
        assert_eq!(keys(&posted(id, "u")), ["id", "posted_url"]);
        assert_eq!(keys(&post_failed(id)), ["id"]);
        assert_eq!(keys(&queue(1, 2, 3)), ["max_concurrent_reviews", "queued", "running"]);
        assert_eq!(keys(&pulls(id)), ["repository_id"]);
        assert_eq!(keys(&limits("claude-cli")), ["provider"]);
        assert_eq!(keys(&settings(3, &["osv".into()])), ["max_concurrent_reviews", "vulnerability_sources"]);
    }

    #[test]
    fn a_finished_review_travels_as_a_count_and_its_headline_never_its_findings() {
        let review: Review = serde_json::from_value(json!({
            "status": "complete", "scope": "x", "files_reviewed": ["a.rs"], "skipped": [], "dropped": 0, "checked": false,
            "guidelines": {"source": "default", "stacks": [], "defaults": ["general"], "notice": null},
            "findings": [{"id": "f-1", "file": "a.rs", "line": 1, "severity": "major", "title": "TITLE-TEXT", "comment": "COMMENT-TEXT",
                          "suggestion": null, "source": "review-changes", "check": null}],
        }))
        .unwrap();
        let v = finished(Uuid::nil(), &StoredRequest::default(), &review, None);
        assert_eq!(keys(&v), ["findings", "follow_up_counts", "headline", "id", "posted_url", "pull", "status"]);
        assert_eq!(v["pull"], Value::Null);
        let pull = StoredRequest { pull_repo: Some("o/n".into()), pull_number: Some(4), ..StoredRequest::default() };
        assert_eq!(finished(Uuid::nil(), &pull, &review, None)["pull"], json!({"repo": "o/n", "number": 4}));
        assert_eq!((v["findings"].as_u64(), &v["follow_up_counts"]), (Some(1), &Value::Null));
        assert!(!v.to_string().contains("COMMENT-TEXT") && !v.to_string().contains("TITLE-TEXT"), "{v}");
    }
}
