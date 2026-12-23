//! The review requests of a run, in order, at most `BATCHES_AT_ONCE` at a
//! time. Without a ceiling that is all. Under one (decision 0041) the order
//! is the order of risk, and the next request starts as soon as it fits
//! beside what was really used and what the calls under way hold. When it
//! does not, it waits for them; only what still does not fit with nothing
//! under way and nothing left to check is left out, and the later, smaller
//! ones are tried.

use super::budget::{refused, Batch, Metered, Size};
use crate::platform::log;
use crate::platform::limits::LimitReached;
use crate::platform::provider::{limit_reached, ChatModel};
use crate::platform::usage::ChatUsage;
use crate::shared::types::DiffFile;
use crate::tools::review_changes::Reviewed;
use anyhow::{anyhow, Result};
use std::collections::{HashSet, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::channel;

/// Requests under way at once.
const BATCHES_AT_ONCE: usize = 3;

/// A request not sent yet: its files, and its context beyond the diff.
#[derive(Debug, Clone)]
pub(super) struct Request {
    /// Its place in the plan.
    pub(super) n: usize,
    pub(super) files: Vec<DiffFile>,
    pub(super) context: Option<String>,
    /// The context's pieces, read and left out.
    pub(super) pieces: (u32, u32),
    pub(super) size: Size,
}

/// A request that was sent, or refused before it was.
pub(super) struct Done {
    pub(super) request: Request,
    pub(super) result: Result<Reviewed>,
    pub(super) used: ChatUsage,
}

/// The same request with fewer files (`smaller`: the files that stay).
pub(super) type Smaller<'a> = &'a dyn Fn(&Request, Vec<DiffFile>) -> Request;

/// The requests still to send, and the files that did not fit.
pub(super) struct Queue {
    waiting: VecDeque<Request>,
    pub(super) left_out: HashSet<String>,
    /// The subscription's limit a request met: no further one is sent.
    pub(super) stopped: Option<LimitReached>,
}

impl Queue {
    pub(super) fn new(requests: Vec<Request>) -> Queue {
        Queue { waiting: requests.into(), left_out: HashSet::new(), stopped: None }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// Takes the files left out from the next request (a large file is in
    /// several); one with no other file is dropped, and the one after it is
    /// next. Its context is read again: nothing is sent for a file that is
    /// not reviewed.
    fn next(&mut self, smaller: Smaller) -> Option<&Request> {
        while let Some(r) = self.waiting.front_mut() {
            if r.files.iter().any(|f| self.left_out.contains(&f.path)) {
                let stay: Vec<DiffFile> = r.files.iter().filter(|f| !self.left_out.contains(&f.path)).cloned().collect();
                if stay.is_empty() {
                    self.waiting.pop_front();
                    continue;
                }
                *r = smaller(r, stay);
            }
            break;
        }
        self.waiting.front()
    }

    /// Empties the queue once the subscription's limit stopped it: the files
    /// that were still to be sent, but those the ceiling had left out.
    pub(super) fn unsent(&mut self) -> Vec<String> {
        let mut files: Vec<String> = Vec::new();
        for f in self.waiting.drain(..).flat_map(|r| r.files) {
            if !self.left_out.contains(&f.path) && !files.contains(&f.path) {
                files.push(f.path);
            }
        }
        files
    }

    /// The later requests with another part of one of the next one's files.
    fn later_parts(&self) -> Vec<&Request> {
        let Some(next) = self.waiting.front() else { return Vec::new() };
        self.waiting.iter().skip(1).filter(|r| r.files.iter().any(|f| next.files.iter().any(|g| g.path == f.path))).collect()
    }

    /// The next request does not fit, and nothing will make room for it. A
    /// file is reviewed whole or left out, so when its other files would go
    /// without the one that goes on in later requests, only that one is.
    fn give_up(&mut self) {
        let Some(next) = self.waiting.front() else { return };
        let later: HashSet<String> = self.later_parts().iter().flat_map(|r| &r.files).map(|f| f.path.clone()).collect();
        let (on, whole): (Vec<String>, Vec<String>) = next.files.iter().map(|f| f.path.clone()).partition(|f| later.contains(f));
        self.left_out.extend(if on.is_empty() || whole.is_empty() { [on, whole].concat() } else { on });
    }
}

/// Sends the requests in order and answers them in the plan's order. It
/// ends when none is left, when the subscription's limit turned one away
/// (`Queue::stopped`; those under way are waited for), or when the next one does not fit while findings
/// wait for their second look: once they had it (`Budget::checking`), it is
/// to be called again. `ask` makes one request; `wait` waits for the summary
/// if that is still being written, and says whether it did.
#[allow(clippy::too_many_arguments)]
pub(super) fn send<'a>(queue: &mut Queue, metered: Option<&Metered<'a>>, model: &dyn ChatModel, ask: &(dyn Fn(&dyn ChatModel, &Request, &mut ChatUsage) -> Result<Reviewed> + Sync), smaller: Smaller, wait: &mut dyn FnMut() -> bool, on_done: &mut dyn FnMut()) -> Vec<Done> {
    let mut done: Vec<Done> = Vec::new();
    std::thread::scope(|s| {
        let (tx, rx) = channel::<Done>();
        let mut under_way = 0;
        loop {
            // One ended: whether a part of a file was refused is known at once.
            let mut end_one = |queue: &mut Queue, under_way: &mut usize| {
                let one = rx.recv().expect("this thread holds a sender");
                if one.result.as_ref().is_err_and(refused) {
                    queue.left_out.extend(one.request.files.iter().map(|f| f.path.clone()));
                }
                if let Some(limit) = one.result.as_ref().err().and_then(limit_reached) {
                    queue.stopped.get_or_insert_with(|| limit.clone());
                }
                done.push(one);
                *under_way -= 1;
                on_done();
            };
            if queue.stopped.is_some() && under_way == 0 {
                break;
            }
            if queue.stopped.is_some() || under_way == BATCHES_AT_ONCE {
                end_one(queue, &mut under_way);
                continue;
            }
            let Some(size) = queue.next(smaller).map(|r| r.size) else {
                if under_way == 0 {
                    break;
                }
                end_one(queue, &mut under_way);
                continue;
            };
            let mut own: Option<Batch<'a>> = None;
            if let Some(m) = metered {
                let later: f64 = queue.later_parts().iter().map(|r| m.budget.rates.expected(r.size)).sum();
                own = m.batch(size, later);
                if own.is_none() {
                    if under_way > 0 {
                        end_one(queue, &mut under_way);
                    } else if !wait() {
                        if m.budget.keeps_room() {
                            break;
                        }
                        queue.give_up();
                    }
                    continue;
                }
            }
            let request = queue.waiting.pop_front().expect("the next one was just looked at");
            under_way += 1;
            let tx = tx.clone();
            let review = log::about_now();
            s.spawn(move || {
                let _review = review.here();
                let mut used = ChatUsage::default();
                let result = catch_unwind(AssertUnwindSafe(|| {
                    let r = match &own {
                        Some(own) => ask(own.model(), &request, &mut used),
                        None => ask(model, &request, &mut used),
                    };
                    // The room it kept becomes what its findings need, in one
                    // step, before anybody hears that it ended.
                    if let (Some(own), Ok(reviewed)) = (own, &r) {
                        own.found(&reviewed.findings, &request.files);
                    }
                    r
                }))
                .unwrap_or_else(|_| Err(anyhow!("the review thread panicked")));
                let _ = tx.send(Done { request, result, used });
            });
        }
    });
    done.sort_by_key(|d| d.request.n);
    done
}

#[cfg(test)]
mod tests {
    use super::super::budget::{Budget, Rate, Rates};
    use super::*;
    use crate::platform::provider::ChatReply;
    use crate::platform::usage::TokenUsage;
    use crate::shared::ceiling::Limit;
    use crate::shared::types::{FileStatus, Finding, Severity};
    use std::sync::Mutex;
    use std::time::Duration;

    fn request(n: usize, files: &[&str], tokens: usize) -> Request {
        let files: Vec<DiffFile> = files.iter().map(|f| DiffFile { path: f.to_string(), old_path: None, status: FileStatus::Modified, binary: false, hunks: vec![] }).collect();
        Request { n, size: Size::new(tokens * 4, &files), files, context: None, pieces: (0, 0) }
    }

    /// Uses `real` tokens a request, and finds so many problems in each.
    struct Uses {
        real: u64,
        finds: usize,
    }
    impl ChatModel for Uses {
        fn complete_json(&self, _: &str, _: &str) -> Result<ChatReply> {
            std::thread::sleep(Duration::from_millis(2));
            Ok(ChatReply { content: None, usage: Some(TokenUsage { prompt_tokens: self.real, completion_tokens: 0 }), cost_usd: None })
        }
    }

    struct Ran {
        /// The requests in the order they started, each its files.
        started: Vec<String>,
        left_out: String,
        used: f64,
        checks: usize,
    }

    /// The whole review: the requests, and the second look of what they
    /// found whenever `send` hands over for it, each of `check` tokens.
    fn run(limit: u64, model: Uses, checks: Option<u64>, requests: Vec<Request>) -> Ran {
        let r = Rate::tokens(false);
        let rates = Rates { review: r, check: r, summary: r, decision: r, decides: false, checks: checks.is_some(), fixes: false };
        let budget = Budget::new(Limit::InputTokens(limit), rates);
        let look = Uses { real: checks.unwrap_or(0), finds: 0 };
        let metered = Metered::new(&budget, &model, Some(&look), None, None);
        let started = Mutex::new(Vec::new());
        let finding = Finding { id: String::new(), file: "?".into(), line: 1, severity: Severity::Major, title: String::new(), comment: String::new(), suggestion: None, source: String::new(), check: None, owasp: None, cwe: None };
        let ask = |llm: &dyn ChatModel, r: &Request, _: &mut ChatUsage| {
            started.lock().unwrap().push(r.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>().join("+"));
            llm.complete_json("", "")?;
            Ok(Reviewed { findings: vec![finding.clone(); model.finds], ..Reviewed::default() })
        };
        let smaller = |r: &Request, files: Vec<DiffFile>| Request { size: Size::new(100 * 4 * files.len(), &files), files, ..r.clone() };
        let mut queue = Queue::new(requests);
        let mut done = 0;
        while !queue.is_empty() {
            let ended = send(&mut queue, Some(&metered), &model, &ask, &smaller, &mut || false, &mut || {});
            assert!(ended.windows(2).all(|w| w[0].request.n < w[1].request.n));
            budget.checking();
            for _ in ended.iter().filter_map(|d| d.result.as_ref().ok()).flat_map(|r| &r.findings) {
                metered.check().complete_json("", "").expect("room was kept for it");
                done += 1;
            }
        }
        let mut left: Vec<String> = queue.left_out.into_iter().collect();
        left.sort();
        assert_eq!(budget.checks_refused(), 0);
        Ran { started: started.into_inner().unwrap(), left_out: left.join(" "), used: budget.used(), checks: done }
    }

    #[test]
    fn what_calls_did_not_use_is_spent_on_the_next_files() {
        let ten = || (0..10).map(|n| request(n, &[&format!("f{n}")], 100)).collect::<Vec<_>>();
        // As expected: three and no more, in order.
        let r = run(350, Uses { real: 100, finds: 0 }, None, ten());
        assert_eq!((r.started.len(), r.left_out.split(' ').count(), r.used), (3, 7, 300.0));
        // A third of it: nine under the same ceiling (270, and 100 more would pass it).
        let r = run(350, Uses { real: 30, finds: 0 }, None, ten());
        assert_eq!((r.started.len(), r.left_out.as_str(), r.used), (9, "f9", 270.0));
        assert_eq!(run(400, Uses { real: 30, finds: 0 }, None, ten()).left_out, "");
    }

    #[test]
    fn room_for_second_looks_not_needed_is_given_back_and_every_finding_is_checked() {
        let ten = || (0..10).map(|n| request(n, &[&format!("f{n}")], 1_000)).collect::<Vec<_>>();
        // Room is kept for four looks of 1,400 a request, so one at a time
        // is all that fits at first; nothing found, all ten do.
        let r = run(17_000, Uses { real: 1_000, finds: 0 }, Some(700), ten());
        assert_eq!((r.left_out.as_str(), r.used), ("", 10_000.0));
        // Found and checked for half of what was kept: the next go on with
        // the other half, once the second looks are done.
        let r = run(17_000, Uses { real: 1_000, finds: 2 }, Some(700), ten());
        assert_eq!(r.checks, r.started.len() * 2);
        assert!(r.started.len() > 4 && r.used <= 17_000.0, "{} {}", r.started.len(), r.used);
    }

    #[test]
    fn the_later_smaller_ones_are_tried_only_when_nothing_is_under_way() {
        // `big` does not fit beside the two before it, but it does once they
        // have ended for less: the small one after it does not jump ahead.
        // (It would not fit after that one: 50 + 50 + 50 + 350 is over 460.)
        let r = run(460, Uses { real: 50, finds: 0 }, None, vec![request(0, &["a"], 100), request(1, &["b"], 100), request(2, &["big"], 350), request(3, &["small"], 50)]);
        assert_eq!((r.started.len(), r.left_out.as_str()), (4, ""));
        // It never fits: the small one after it does.
        let r = run(500, Uses { real: 100, finds: 0 }, None, vec![request(0, &["a"], 100), request(1, &["big"], 450), request(2, &["small"], 50)]);
        assert_eq!((r.started, r.left_out.as_str()), (["a", "small"].map(String::from).to_vec(), "big"));
    }

    #[test]
    fn a_file_in_several_requests_is_started_only_when_the_rest_of_it_should_fit() {
        let of = || vec![request(0, &["a", "big"], 200), request(1, &["big"], 300), request(2, &["big", "b"], 200), request(3, &["c"], 100)];
        let r = run(800, Uses { real: 100, finds: 0 }, None, of());
        assert_eq!((r.started.len(), r.left_out.as_str()), (4, ""));
        // Too large as a whole: `a` and `b` go without its parts.
        let r = run(450, Uses { real: 100, finds: 0 }, None, of());
        let mut started = r.started.clone();
        started.sort();
        assert_eq!((started, r.left_out.as_str()), (["a", "b", "c"].map(String::from).to_vec(), "big"));
    }

    #[test]
    fn the_ceiling_is_passed_by_no_more_than_the_calls_under_way() {
        let ten = (0..10).map(|n| request(n, &[&format!("f{n}")], 100)).collect::<Vec<_>>();
        // Each uses three times what is expected of it.
        let r = run(400, Uses { real: 300, finds: 0 }, None, ten);
        assert!(r.started.len() <= BATCHES_AT_ONCE && r.used <= 900.0, "{} {}", r.started.len(), r.used);
        assert!(r.left_out.split(' ').count() >= 7);
    }
}
