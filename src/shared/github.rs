//! A git host's pull requests: the `GitHost` trait and GitHub's REST API
//! behind it. Plain calls and plain data: which pull requests to review,
//! what a review says and when to post it belong to the tools and the
//! modules above. Tests use a fake `GitHost`; nothing here is called
//! without a network.
//!
//! The token is sent only in the `Authorization` header and never appears
//! in an error or a log line.

use super::merge_check::{CommitStatus, MAX_DESCRIPTION};
use super::threads::{Heard, ReviewComment, Thread, ThreadMessage};
use super::types::{InlineComment, short_sha, CommentReactions, Comparison, FileEntry, PostedReview, PullRequest, PullState, PullStatus, RepoInfo, ReviewPost, Tree};
use crate::platform::log::{instead, ours, told, Named, Reason, Told, ToldWith};
use anyhow::{Context, Result};
use reqwest::blocking::{Client, RequestBuilder, Response};
use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;

/// GitHub's API, unless `REVIEWER_GITHUB_API_URL` says otherwise.
pub const DEFAULT_API_URL: &str = "https://api.github.com";

/// Pages of 100 read at most when listing pull requests.
const MAX_PAGES: u32 = 10;

/// What the reviewer needs from a git host.
pub trait GitHost: Sync {
    /// The repository `owner/name`, when it exists and the token can see it.
    fn repository(&self, full_name: &str) -> Result<RepoInfo>;
    /// Its open pull requests, drafts included, in the host's order.
    fn open_pulls(&self, full_name: &str) -> Result<Vec<PullRequest>>;
    fn pull(&self, full_name: &str, number: u64) -> Result<PullRequest>;
    /// The same while it is open, as `open_pulls` would list it; `None`
    /// once it is closed or merged.
    fn open_pull(&self, full_name: &str, number: u64) -> Result<Option<PullRequest>> {
        let _ = (full_name, number);
        Err(ours("this git host cannot say whether one pull request is open", &[]))
    }
    /// The pull request's unified diff (its base's merge base against its head).
    fn pull_diff(&self, full_name: &str, number: u64) -> Result<String>;
    /// A file's text at a branch or commit; `None` when it is not there.
    fn file_at(&self, full_name: &str, path: &str, git_ref: &str) -> Result<Option<String>>;
    /// Posts one review that only comments. An error the host answered
    /// carries its status as a `HostError`.
    fn post_review(&self, full_name: &str, number: u64, review: &ReviewPost) -> Result<PostedReview>;
    /// The review posted by the login we post as, with exactly this body,
    /// against this commit, since `since`; `None` when there is none.
    fn find_review(&self, full_name: &str, number: u64, review: &ReviewPost, since: chrono::DateTime<chrono::Utc>) -> Result<Option<PostedReview>> {
        let _ = (full_name, number, review, since);
        Err(ours("this git host cannot look for a posted review", &[]))
    }
    /// Every file of the repository at a commit (blobs only: no folders,
    /// links or submodules), saying when the host listed only part of
    /// them. A host that cannot list files says so as an error.
    fn tree(&self, full_name: &str, sha: &str) -> Result<Tree> {
        let _ = (full_name, sha);
        Err(ours("this git host cannot list a repository's files", &[]))
    }
    /// How `head` compares with `base` (two commit ids), and, when `head`
    /// descends from `base` (`ahead`), the unified diff between them. A
    /// host that cannot compare says so as an error.
    fn compare(&self, full_name: &str, base: &str, head: &str) -> Result<Comparison> {
        let _ = (full_name, base, head);
        Err(ours("this git host cannot compare two commits", &[]))
    }
    /// The merge base of `base` (a branch or commit) and `head` (a commit):
    /// the commit id where they last met. A host that cannot say so
    /// answers an error.
    fn merge_base(&self, full_name: &str, base: &str, head: &str) -> Result<String> {
        let _ = (full_name, base, head);
        Err(ours("this git host cannot find a merge base", &[]))
    }
    /// Whether a pull request is open, closed or merged, and its head. A
    /// host that cannot say answers an error.
    fn pull_state(&self, full_name: &str, number: u64) -> Result<PullState> {
        let _ = (full_name, number);
        Err(ours("this git host cannot say whether a pull request is open", &[]))
    }
    /// The line comments of one posted review (`review_id`: the host's id
    /// of the review), each with its reaction counts. One request for up
    /// to 100 comments (a review posts at most 30). A host that cannot list
    /// them answers an error.
    fn review_comments(&self, full_name: &str, number: u64, review_id: u64) -> Result<Vec<CommentReactions>> {
        let _ = (full_name, number, review_id);
        Err(ours("this git host cannot list a review's comments", &[]))
    }
    /// Sets a commit's status (the merge check), replacing the one of the
    /// same context. An error the host answered carries its status as a
    /// `HostError`. A host that has no commit statuses answers an error.
    fn set_status(&self, full_name: &str, sha: &str, status: &CommitStatus) -> Result<()> {
        let _ = (full_name, sha, status);
        Err(ours("this git host cannot set a commit's status", &[]))
    }
    /// The login this host is asked and posted to as.
    fn login(&self) -> Result<String> {
        Err(ours("this git host cannot say whose login it is asked with", &[]))
    }
    /// The line comments of one posted review, with their ids and texts.
    fn posted_comments(&self, full_name: &str, number: u64, review_id: u64) -> Result<Vec<ReviewComment>> {
        let _ = (full_name, number, review_id);
        Err(ours("this git host cannot list a review's comments", &[]))
    }
    /// The repository's line comments written or edited since a time, of
    /// all its pull requests. With the tag of the last answer to the same
    /// question, a host answers `Unchanged` at no cost.
    fn comments_since(&self, full_name: &str, since: chrono::DateTime<chrono::Utc>, tag: Option<&str>) -> Result<Heard> {
        let _ = (full_name, since, tag);
        Err(ours("this git host cannot list a repository's comments", &[]))
    }
    /// One line comment; `None` when it is not there (removed).
    fn comment(&self, full_name: &str, id: i64) -> Result<Option<ReviewComment>> {
        let _ = (full_name, id);
        Err(ours("this git host cannot give a comment", &[]))
    }
    /// The thread whose first comment is `root`; `None` when the pull
    /// request has none (its comments were removed).
    fn thread(&self, full_name: &str, number: u64, root: i64) -> Result<Option<Thread>> {
        let _ = (full_name, number, root);
        Err(ours("this git host cannot give a thread", &[]))
    }
    /// Posts a reply in the thread whose first comment is `root`.
    fn reply(&self, full_name: &str, number: u64, root: i64, body: &str) -> Result<ReviewComment> {
        let _ = (full_name, number, root, body);
        Err(ours("this git host cannot post a reply", &[]))
    }
}

/// An answer from the host that was not a success: its HTTP status and a
/// sentence a user can act on.
#[derive(Debug, Clone, PartialEq)]
pub struct HostError {
    pub status: u16,
    pub message: String,
    /// It refused for asking too much (a 429, or GitHub's 403 for a rate
    /// limit), not for what was asked.
    pub rate_limited: bool,
    /// How many seconds it said to wait before asking again.
    pub retry_after: Option<u64>,
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HostError {}

/// A host's error for the server's log: its status in our words, never the
/// host's, which can repeat what it was sent.
pub fn status_only(e: &(dyn std::error::Error + 'static)) -> Option<String> {
    let h = e.downcast_ref::<HostError>()?;
    Some(if h.rate_limited { format!("GitHub's rate limit was reached ({})", h.status) } else { format!("GitHub answered {}", h.status) })
}

/// The status of a host's answer inside an error, when it was one.
pub fn host_status(e: &anyhow::Error) -> Option<u16> {
    e.downcast_ref::<HostError>().map(|h| h.status)
}

/// A request that was sent and whose answer never came whole: a timeout, a
/// lost connection. What it asked for may have been done.
struct AnswerLost;

/// Whether a request that failed like this may have been done all the same:
/// its answer was lost, or it was the host's own failure (a 5xx).
pub fn may_be_done(e: &anyhow::Error) -> bool {
    e.downcast_ref::<ToldWith>().is_some_and(|t| t.fact::<AnswerLost>().is_some()) || host_status(e).is_some_and(|s| s >= 500)
}

/// An app's login has `[bot]` at its end in one of GitHub's APIs only.
pub fn same_login(a: &str, b: &str) -> bool {
    let plain = |s: &str| s.trim_end_matches("[bot]").to_ascii_lowercase();
    plain(a) == plain(b)
}

/// GitHub's REST API (or GitHub Enterprise's, or a stand-in at `api_url`).
#[derive(Clone)]
pub struct GitHubApi {
    pub api_url: String,
    /// Without one only public repositories can be read, at a low rate,
    /// and nothing can be posted.
    pub token: Option<String>,
}

impl std::fmt::Debug for GitHubApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitHubApi").field("api_url", &self.api_url).field("token", &self.token.as_ref().map(|_| "<set>")).finish()
    }
}

/// Where the GitHub token came from. The token itself is never shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum TokenSource {
    /// `REVIEWER_GITHUB_TOKEN`, `GITHUB_TOKEN` or `GH_TOKEN` (or the flag).
    #[serde(rename = "environment")]
    Environment,
    /// The GitHub CLI's login on this machine (`gh auth token`).
    #[serde(rename = "gh")]
    GhCli,
}

impl TokenSource {
    pub fn describe(self) -> &'static str {
        match self {
            TokenSource::Environment => "a token from the environment",
            TokenSource::GhCli => "the GitHub CLI's login on this machine (gh auth token)",
        }
    }
}

/// The variables read for a token, in order.
pub const TOKEN_VARS: [&str; 3] = ["REVIEWER_GITHUB_TOKEN", "GITHUB_TOKEN", "GH_TOKEN"];

/// The GitHub token to use: `REVIEWER_GITHUB_TOKEN`, then `GITHUB_TOKEN`,
/// then `GH_TOKEN`, then the GitHub CLI's login (`gh auth token`), so a
/// machine where someone has run `gh auth login` needs nothing else.
/// `None` when there is none; a missing `gh` is not an error.
pub fn resolve_token() -> Option<(String, TokenSource)> {
    resolve_token_with(&|name| std::env::var(name).ok(), &gh_auth_token)
}

/// `resolve_token` with the environment and `gh` given (the tests' seam).
pub fn resolve_token_with(env: &dyn Fn(&str) -> Option<String>, gh: &dyn Fn() -> Option<String>) -> Option<(String, TokenSource)> {
    let clean = |t: Option<String>| t.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    TOKEN_VARS
        .iter()
        .find_map(|name| clean(env(name)))
        .map(|t| (t, TokenSource::Environment))
        .or_else(|| clean(gh()).map(|t| (t, TokenSource::GhCli)))
}

/// `gh auth token`, run as a program (no shell) for at most 5 seconds.
/// Any failure (no `gh`, not logged in, too slow) is `None`.
fn gh_auth_token() -> Option<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new("gh").args(["auth", "token"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).env("GH_PROMPT_DISABLED", "1").spawn().ok()?;
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) | Err(_) => return None,
            Ok(None) if started.elapsed() > Duration::from_secs(5) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(child.stdout.as_mut()?, &mut out).ok()?;
    Some(out.trim().to_string()).filter(|t| !t.is_empty())
}

/// `owner/name` from what a person pastes: `owner/name` or
/// `https://github.com/owner/name`, with or without `.git` or a trailing
/// slash. Each part is letters, digits, `.`, `_` and `-` only.
pub fn parse_repo(input: &str) -> Result<String> {
    let s = input.trim();
    let rest = s.strip_prefix("https://github.com/").unwrap_or(s);
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let parts: Vec<&str> = rest.split('/').collect();
    let part_ok = |p: &str| !p.is_empty() && p.len() <= 100 && !p.contains("..") && p != "." && p.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if parts.len() != 2 || !parts.iter().all(|p| part_ok(p)) {
        return Err(instead("not a GitHub repository: give owner/name or https://github.com/owner/name", &[], format!("\"{}\" is not a GitHub repository: give owner/name or https://github.com/owner/name.", s.chars().take(200).collect::<String>())));
    }
    Ok(format!("{}/{}", parts[0], parts[1]))
}

/// A pull request from `owner/name#12` or
/// `https://github.com/owner/name/pull/12` (anything after the number,
/// such as `/files`, is ignored).
pub fn parse_pull(input: &str) -> Result<(String, u64)> {
    let s = input.trim();
    let bad = || instead("not a pull request: give owner/name#12 or https://github.com/owner/name/pull/12", &[], format!("\"{}\" is not a pull request: give owner/name#12 or https://github.com/owner/name/pull/12.", s.chars().take(200).collect::<String>()));
    let (repo, number) = if let Some(rest) = s.strip_prefix("https://github.com/") {
        let (repo, after) = rest.split_once("/pull/").ok_or_else(bad)?;
        (repo, after.split(['/', '?', '#']).next().unwrap_or(""))
    } else if let Some((repo, n)) = s.split_once('#') {
        (repo, n)
    } else {
        return Err(bad());
    };
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let number: u64 = number.parse().map_err(|_| bad())?;
    if number == 0 {
        return Err(bad());
    }
    Ok((parse_repo(repo).map_err(|_| bad())?, number))
}

fn str_of(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

fn time_of(v: &Value, key: &'static str) -> Result<chrono::DateTime<chrono::Utc>> {
    let s = v[key].as_str().ok_or_else(|| ours("GitHub's answer had no {}", &[&key]))?;
    Ok(chrono::DateTime::parse_from_rfc3339(s).with_context(|| Told::instead("GitHub's {} is not a time", &[&key], format!("GitHub's {key} \"{s}\" is not a time")))?.with_timezone(&chrono::Utc))
}

/// A pull request from GitHub's JSON.
fn pull_of(v: &Value) -> Result<PullRequest> {
    Ok(PullRequest {
        number: v["number"].as_u64().ok_or_else(|| ours("GitHub's answer is not a pull request", &[]))?,
        title: str_of(v, "title"),
        author: v["user"]["login"].as_str().unwrap_or("someone").to_string(),
        author_is_bot: v["user"]["type"].as_str() == Some("Bot"),
        draft: v["draft"].as_bool().unwrap_or(false),
        head_sha: str_of(&v["head"], "sha"),
        base_ref: str_of(&v["base"], "ref"),
        head_ref: str_of(&v["head"], "ref"),
        html_url: str_of(v, "html_url"),
        created_at: time_of(v, "created_at")?,
        updated_at: time_of(v, "updated_at")?,
    })
}

/// The pull request when GitHub's JSON says it is open. An answer that does
/// not say is an error.
fn open_pull_of(v: &Value) -> Result<Option<PullRequest>> {
    Ok(if pull_state_of(v)?.state == PullStatus::Open { Some(pull_of(v)?) } else { None })
}

/// A repository's files from GitHub's tree JSON (`git/trees/{sha}?recursive=1`):
/// its blobs, with their ids and sizes; links (mode 120000), submodules and
/// a blob whose size is not given (its size limit could not be applied)
/// are left out.
fn tree_of(v: &Value) -> Result<Tree> {
    let items = v["tree"].as_array().ok_or_else(|| ours("GitHub's answer is not a tree of files", &[]))?;
    let files = items
        .iter()
        .filter(|i| i["type"].as_str() == Some("blob") && i["mode"].as_str() != Some("120000"))
        .filter_map(|i| Some(FileEntry { path: i["path"].as_str()?.to_string(), blob: i["sha"].as_str().map(str::to_owned), size: i["size"].as_u64()? }))
        .collect();
    Ok(Tree { files, truncated: v["truncated"].as_bool().unwrap_or(false) })
}

/// The status of GitHub's comparison JSON: one of the four words it uses.
fn comparison_status(v: &Value) -> Result<String> {
    match v["status"].as_str() {
        Some(s @ ("ahead" | "behind" | "diverged" | "identical")) => Ok(s.to_string()),
        _ => Err(ours("GitHub's answer is not a comparison of two commits", &[])),
    }
}

/// The merge base in GitHub's comparison JSON (`merge_base_commit.sha`).
fn merge_base_of(v: &Value) -> Result<String> {
    match v["merge_base_commit"]["sha"].as_str() {
        Some(s) if !s.is_empty() => Ok(s.to_string()),
        _ => Err(ours("GitHub's comparison did not say where the two met (no merge base)", &[])),
    }
}

/// A pull request's state from GitHub's JSON: `merged` when `merged_at`
/// is set, else its `state` (`open` or `closed`).
fn pull_state_of(v: &Value) -> Result<PullState> {
    let merged = v["merged"].as_bool() == Some(true) || v["merged_at"].as_str().is_some();
    let state = match v["state"].as_str() {
        Some("closed") if merged => PullStatus::Merged,
        Some("closed") => PullStatus::Closed,
        Some("open") => PullStatus::Open,
        _ => return Err(ours("GitHub's answer did not say whether the pull request is open", &[])),
    };
    let head_sha = str_of(&v["head"], "sha");
    if head_sha.is_empty() {
        return Err(ours("GitHub's answer did not say the pull request's head", &[]));
    }
    let closed_at = match state {
        PullStatus::Open => None,
        _ => v["merged_at"].as_str().or(v["closed_at"].as_str()).and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|t| t.with_timezone(&chrono::Utc)),
    };
    Ok(PullState { state, head_sha, closed_at })
}

/// A review's line comments from GitHub's JSON, with their `+1` and `-1`
/// counts; nothing else of them is kept (no author, no text). A comment
/// without a `reactions` summary is an error: no counts is not zero.
fn review_comments_of(v: &Value) -> Result<Vec<CommentReactions>> {
    let items = v.as_array().ok_or_else(|| ours("GitHub's list of review comments could not be read", &[]))?;
    items
        .iter()
        .map(|c| {
            let r = c["reactions"].as_object().ok_or_else(|| ours("GitHub's review comments carried no reaction counts", &[]))?;
            let count = |k: &str| r.get(k).and_then(Value::as_u64).unwrap_or(0).min(u32::MAX as u64) as u32;
            let line = c["original_line"].as_u64().or(c["line"].as_u64()).and_then(|n| u32::try_from(n).ok());
            Ok(CommentReactions { review_id: c["pull_request_review_id"].as_u64(), path: str_of(c, "path"), line, up: count("+1"), down: count("-1") })
        })
        .collect()
}

/// A line comment from GitHub's JSON.
fn comment_of(v: &Value) -> Result<ReviewComment> {
    let pull = v["pull_request_url"].as_str().and_then(|u| u.rsplit('/').next()).and_then(|n| n.parse().ok());
    let author = v["user"]["login"].as_str().unwrap_or("someone").to_string();
    Ok(ReviewComment {
        id: v["id"].as_i64().ok_or_else(|| ours("GitHub's answer is not a review comment", &[]))?,
        in_reply_to: v["in_reply_to_id"].as_i64(),
        pull: pull.ok_or_else(|| ours("GitHub's review comment did not say its pull request", &[]))?,
        path: str_of(v, "path"),
        line: v["original_line"].as_u64().or(v["line"].as_u64()).and_then(|n| u32::try_from(n).ok()),
        body: str_of(v, "body"),
        author_is_bot: v["user"]["type"].as_str() == Some("Bot") || author.ends_with("[bot]"),
        author,
        association: str_of(v, "author_association"),
        html_url: str_of(v, "html_url"),
        created_at: time_of(v, "created_at")?,
        updated_at: time_of(v, "updated_at")?,
    })
}

fn comments_of(v: &Value) -> Result<Vec<ReviewComment>> {
    v.as_array().ok_or_else(|| ours("GitHub's list of review comments could not be read", &[]))?.iter().map(comment_of).collect()
}

/// Whether a thread is resolved is only in GitHub's GraphQL API. A comment's
/// id is read from its address: `databaseId` does not hold today's ids.
const THREADS_QUERY: &str = "query($owner:String!,$name:String!,$number:Int!,$after:String){repository(owner:$owner,name:$name){pullRequest(number:$number){reviewThreads(first:50,after:$after){pageInfo{hasNextPage endCursor}nodes{isResolved line root:comments(first:1){nodes{url}}newest:comments(last:20){nodes{url body author{login __typename}}}}}}}}";

/// `…#discussion_r123`: 123.
fn comment_id(v: &Value) -> Option<i64> {
    v["url"].as_str()?.rsplit_once("#discussion_r")?.1.parse().ok()
}

/// The thread whose first comment is `root` in one page of GitHub's answer,
/// and where the next page starts when there is one.
fn thread_of(v: &Value, root: i64) -> Result<(Option<Thread>, Option<String>)> {
    if let Some(e) = v["errors"].as_array().and_then(|e| e.first()) {
        return Err(told("GitHub would not give the pull request's threads: ", &[], e["message"].as_str().unwrap_or("no reason given").chars().take(300).collect::<String>()));
    }
    let threads = &v["data"]["repository"]["pullRequest"]["reviewThreads"];
    let nodes = threads["nodes"].as_array().ok_or_else(|| ours("GitHub's answer has no review threads", &[]))?;
    let found = nodes.iter().find(|t| comment_id(&t["root"]["nodes"][0]) == Some(root));
    let thread = found
        .map(|t| -> Result<Thread> {
            let messages = t["newest"]["nodes"].as_array().into_iter().flatten();
            Ok(Thread {
                // Not said is not "open": an answer must not go to a resolved thread.
                resolved: t["isResolved"].as_bool().ok_or_else(|| ours("GitHub did not say whether the thread is resolved", &[]))?,
                line: t["line"].as_u64().and_then(|n| u32::try_from(n).ok()),
                messages: messages
                    .filter_map(|m| {
                        Some(ThreadMessage {
                            id: comment_id(m)?,
                            author: m["author"]["login"].as_str().unwrap_or("someone").to_string(),
                            author_is_bot: m["author"]["__typename"].as_str() == Some("Bot"),
                            body: str_of(m, "body"),
                        })
                    })
                    .collect(),
            })
        })
        .transpose()?;
    let next = threads["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false).then(|| threads["pageInfo"]["endCursor"].as_str().map(str::to_owned)).flatten();
    Ok((thread, next))
}

/// What GitHub's commit status API takes.
fn status_body(s: &CommitStatus) -> Value {
    let mut body = json!({"state": s.state.name(), "context": s.context, "description": s.description.chars().take(MAX_DESCRIPTION).collect::<String>()});
    if let Some(url) = &s.target_url {
        body["target_url"] = json!(url);
    }
    body
}

/// A refused status in words that name the permission: GitHub answers 403
/// to a token without it, or 404 to a classic one (as for a commit it does
/// not have). A rate limit keeps its own sentence.
fn status_refused(h: HostError, sha: &str, full_name: &str) -> HostError {
    const NEEDS: &str = "the token needs to write commit statuses (a fine-grained token: \"Commit statuses: Read and write\"; a classic one: repo or repo:status; a GitHub Actions token: statuses: write)";
    let message = match h.status {
        403 if !h.rate_limited => format!("GitHub refused to set a commit status on {full_name} (403): {NEEDS}."),
        404 => format!("GitHub would not set a status on commit {} of {full_name} (404): {NEEDS}, or the commit is not there.", short_sha(sha)),
        _ => return h,
    };
    HostError { message, ..h }
}

/// Each `/`-separated part of a path, percent-encoded where needed.
fn encode_path(path: &str) -> String {
    path.split('/').map(encode).collect::<Vec<_>>().join("/")
}

fn encode(part: &str) -> String {
    part.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// GitHub's rate limit as its last answer told it (`x-ratelimit-*`
/// headers), for the server's health; `None` until an answer carried them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RateLimit {
    pub remaining: u64,
    pub limit: Option<u64>,
    /// When the limit starts again.
    pub resets_at: Option<chrono::DateTime<chrono::Utc>>,
    /// When the answer that said so came.
    pub seen_at: chrono::DateTime<chrono::Utc>,
}

static LAST_RATE_LIMIT: std::sync::Mutex<Option<RateLimit>> = std::sync::Mutex::new(None);

/// The rate limit GitHub's last answer to this process gave, if any.
pub fn last_rate_limit() -> Option<RateLimit> {
    LAST_RATE_LIMIT.lock().map(|g| g.clone()).unwrap_or(None)
}

/// Whether an answer's rate limit should replace the one kept: answers to
/// requests made at about the same time may arrive in either order, so
/// within one window (the same reset) the lower `remaining` is the newer;
/// a later window replaces an earlier one, never the other way round.
/// Without a reset time, the one seen later wins. (One server talks to one
/// GitHub with one token, so one value is kept per process.)
fn replaces(kept: Option<&RateLimit>, seen: &RateLimit) -> bool {
    let Some(kept) = kept else { return true };
    match (kept.resets_at, seen.resets_at) {
        (Some(a), Some(b)) if b > a => true,
        (Some(a), Some(b)) if b < a => false,
        (Some(_), Some(_)) => seen.remaining <= kept.remaining,
        _ => seen.seen_at >= kept.seen_at,
    }
}

/// Reads the rate limit from an answer's headers; `None` without them.
fn rate_limit_of(headers: &reqwest::header::HeaderMap) -> Option<RateLimit> {
    let number = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
    Some(RateLimit {
        remaining: number("x-ratelimit-remaining")?,
        limit: number("x-ratelimit-limit"),
        resets_at: number("x-ratelimit-reset").and_then(|r| chrono::DateTime::from_timestamp(r as i64, 0)),
        seen_at: chrono::Utc::now(),
    })
}

impl GitHubApi {
    fn client() -> Result<Client> {
        Ok(Client::builder().timeout(Duration::from_secs(60)).build()?)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.api_url.trim_end_matches('/'))
    }

    fn request(&self, builder: RequestBuilder, accept: &str) -> RequestBuilder {
        let b = builder.header("User-Agent", "reviewer").header("Accept", accept).header("X-GitHub-Api-Version", "2022-11-28");
        match &self.token {
            Some(t) => b.bearer_auth(t),
            None => b,
        }
    }

    /// Sends and turns a failure into a sentence; `what` names the thing
    /// asked for ("owner/name", "pull request #3 of owner/name").
    fn send(&self, builder: RequestBuilder, accept: &str, what: &str) -> Result<Response> {
        let resp = self.request(builder, accept).send().map_err(|e| {
            let (sent, why) = (!e.is_connect(), e.why());
            let told = Told::instead("GitHub could not be reached ({}): {}", &[&Named(&self.api_url), &why], format!("GitHub could not be reached ({}): {}", self.api_url, e.without_url()));
            if sent { ToldWith::new(told, AnswerLost).into() } else { anyhow::Error::from(told) }
        })?;
        if let (Some(seen), Ok(mut last)) = (rate_limit_of(resp.headers()), LAST_RATE_LIMIT.lock()) {
            if replaces(last.as_ref(), &seen) {
                *last = Some(seen);
            }
        }
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status().as_u16();
        let remaining = resp.headers().get("x-ratelimit-remaining").and_then(|v| v.to_str().ok()).map(str::to_owned);
        let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
        let reset = resp.headers().get("x-ratelimit-reset").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<i64>().ok());
        let text = resp.text().unwrap_or_default();
        let said: String = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["message"].as_str().map(str::to_owned)).unwrap_or_default().chars().take(300).collect();
        let rate_limited = status == 429 || (status == 403 && (remaining.as_deref() == Some("0") || said.to_ascii_lowercase().contains("rate limit")));
        // Without Retry-After, a used-up limit says when it starts again.
        let retry_after = retry_after.or_else(|| reset.filter(|_| rate_limited && remaining.as_deref() == Some("0")).map(|r| (r - chrono::Utc::now().timestamp()).max(0) as u64));
        let message = match status {
            401 => "GitHub refused the token (401): it may be wrong or expired; check REVIEWER_GITHUB_TOKEN, GITHUB_TOKEN or GH_TOKEN, or log in again with `gh auth login`.".to_string(),
            _ if rate_limited => {
                let when = reset.and_then(|r| chrono::DateTime::from_timestamp(r, 0)).map(|t| format!(" after {}", t.format("%H:%M UTC"))).unwrap_or_default();
                format!("GitHub's rate limit was reached ({status}); try again{when}.")
            }
            403 => format!("GitHub refused access to {what} (403): the token needs read access to its contents and pull requests (and write access to pull requests to post). {said}"),
            404 => format!("GitHub has no {what}, or the token cannot see it (404)."),
            406 => format!("GitHub would not produce the diff of {what} (406), usually because it is too large: review a smaller change. {said}"),
            422 => format!("GitHub would not accept this for {what} (422): {said}"),
            _ => format!("GitHub answered {status} for {what}. {said}"),
        };
        Err(HostError { status, message: message.trim().to_string(), rate_limited, retry_after }.into())
    }

    fn json(&self, path: &str, what: &str) -> Result<Value> {
        let resp = self.send(Self::client()?.get(self.url(path)), "application/vnd.github+json", what)?;
        resp.json().with_context(|| format!("GitHub's answer about {what} could not be read"))
    }

    /// GraphQL's address: beside the REST API's, `/api/graphql` on GitHub
    /// Enterprise (whose REST API is at `/api/v3`).
    fn graphql_url(&self) -> String {
        let api = self.api_url.trim_end_matches('/');
        format!("{}/graphql", api.strip_suffix("/v3").unwrap_or(api))
    }
}

impl GitHost for GitHubApi {
    fn repository(&self, full_name: &str) -> Result<RepoInfo> {
        let v = self.json(&format!("/repos/{full_name}"), &format!("repository {full_name}"))?;
        Ok(RepoInfo {
            full_name: v["full_name"].as_str().unwrap_or(full_name).to_string(),
            default_branch: v["default_branch"].as_str().unwrap_or("main").to_string(),
            private: v["private"].as_bool().unwrap_or(false),
        })
    }

    fn open_pulls(&self, full_name: &str) -> Result<Vec<PullRequest>> {
        let mut out = Vec::new();
        for page in 1..=MAX_PAGES {
            let v = self.json(&format!("/repos/{full_name}/pulls?state=open&per_page=100&page={page}"), &format!("repository {full_name}"))?;
            let items = v.as_array().ok_or_else(|| ours("GitHub's list of pull requests could not be read", &[]))?;
            for item in items {
                out.push(pull_of(item)?);
            }
            if items.len() < 100 {
                break;
            }
        }
        Ok(out)
    }

    fn pull(&self, full_name: &str, number: u64) -> Result<PullRequest> {
        pull_of(&self.json(&format!("/repos/{full_name}/pulls/{number}"), &format!("pull request #{number} of {full_name}"))?)
    }

    fn open_pull(&self, full_name: &str, number: u64) -> Result<Option<PullRequest>> {
        open_pull_of(&self.json(&format!("/repos/{full_name}/pulls/{number}"), &format!("pull request #{number} of {full_name}"))?)
    }

    fn pull_diff(&self, full_name: &str, number: u64) -> Result<String> {
        let what = format!("pull request #{number} of {full_name}");
        let resp = self.send(Self::client()?.get(self.url(&format!("/repos/{full_name}/pulls/{number}"))), "application/vnd.github.v3.diff", &what)?;
        resp.text().with_context(|| format!("reading the diff of {what}"))
    }

    fn file_at(&self, full_name: &str, path: &str, git_ref: &str) -> Result<Option<String>> {
        let url = self.url(&format!("/repos/{full_name}/contents/{}?ref={}", encode_path(path), encode(git_ref)));
        match self.send(Self::client()?.get(url), "application/vnd.github.raw+json", &format!("{path} at {git_ref} in {full_name}")) {
            Ok(resp) => Ok(Some(resp.text()?)),
            Err(e) if host_status(&e) == Some(404) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn tree(&self, full_name: &str, sha: &str) -> Result<Tree> {
        crate::shared::git::check_revision(sha)?;
        let v = self.json(&format!("/repos/{full_name}/git/trees/{}?recursive=1", encode(sha)), &format!("the files of {full_name} at {sha}"))?;
        tree_of(&v)
    }

    fn compare(&self, full_name: &str, base: &str, head: &str) -> Result<Comparison> {
        crate::shared::git::check_revision(base)?;
        crate::shared::git::check_revision(head)?;
        let path = format!("/repos/{full_name}/compare/{}...{}", encode(base), encode(head));
        let what = format!("the comparison of {} and {} in {full_name}", short_sha(base), short_sha(head));
        // `per_page=1`: only the status is read, not the commits listed.
        let v = self.json(&format!("{path}?per_page=1"), &what)?;
        let status = comparison_status(&v)?;
        if status != "ahead" {
            return Ok(Comparison { status, diff: String::new() });
        }
        let resp = self.send(Self::client()?.get(self.url(&path)), "application/vnd.github.v3.diff", &what)?;
        Ok(Comparison { status, diff: resp.text().with_context(|| format!("reading {what}"))? })
    }

    fn merge_base(&self, full_name: &str, base: &str, head: &str) -> Result<String> {
        crate::shared::git::check_revision(base)?;
        crate::shared::git::check_revision(head)?;
        let what = format!("the merge base of {base} and {} in {full_name}", short_sha(head));
        let v = self.json(&format!("/repos/{full_name}/compare/{}...{}?per_page=1", encode(base), encode(head)), &what)?;
        merge_base_of(&v)
    }

    fn pull_state(&self, full_name: &str, number: u64) -> Result<PullState> {
        pull_state_of(&self.json(&format!("/repos/{full_name}/pulls/{number}"), &format!("pull request #{number} of {full_name}"))?)
    }

    fn review_comments(&self, full_name: &str, number: u64, review_id: u64) -> Result<Vec<CommentReactions>> {
        let what = format!("the comments of review {review_id} on pull request #{number} of {full_name}");
        review_comments_of(&self.json(&format!("/repos/{full_name}/pulls/{number}/reviews/{review_id}/comments?per_page=100"), &what)?)
    }

    fn post_review(&self, full_name: &str, number: u64, review: &ReviewPost) -> Result<PostedReview> {
        if self.token.is_none() {
            return Err(ours("No GitHub token is set, so nothing can be posted: set REVIEWER_GITHUB_TOKEN (or GITHUB_TOKEN).", &[]));
        }
        let comments: Vec<Value> = review.comments.iter().map(comment_body).collect();
        let body = json!({"commit_id": review.commit_id, "body": review.body, "event": "COMMENT", "comments": comments});
        let what = format!("pull request #{number} of {full_name}");
        let resp = self.send(Self::client()?.post(self.url(&format!("/repos/{full_name}/pulls/{number}/reviews"))).json(&body), "application/vnd.github+json", &what)?;
        let v: Value = resp.json().map_err(|e| ToldWith::new(Told::ours("GitHub's answer to the posted review could not be read: {}", &[&e.why()]), AnswerLost))?;
        Ok(PostedReview { html_url: str_of(&v, "html_url") })
    }

    fn find_review(&self, full_name: &str, number: u64, review: &ReviewPost, since: chrono::DateTime<chrono::Utc>) -> Result<Option<PostedReview>> {
        let us = self.login()?;
        let what = format!("the reviews of pull request #{number} of {full_name}");
        // GitHub may give the text back without the line ends it had.
        let text = |s: &str| s.replace("\r\n", "\n").trim().to_string();
        let body = text(&review.body);
        let mut found = None;
        for page in 1..=MAX_PAGES {
            let v = self.json(&format!("/repos/{full_name}/pulls/{number}/reviews?per_page=100&page={page}"), &what)?;
            let Some(items) = v.as_array() else { return Err(instead("GitHub's answer about a pull request's reviews could not be read", &[], format!("GitHub's answer about {what} could not be read"))) };
            // Listed the oldest first: the last one that fits is the newest.
            found = items
                .iter()
                .filter(|r| same_login(r["user"]["login"].as_str().unwrap_or_default(), &us) && r["commit_id"] == review.commit_id.as_str())
                .filter(|r| r["submitted_at"].as_str().and_then(|t| t.parse::<chrono::DateTime<chrono::Utc>>().ok()).is_some_and(|t| t >= since))
                .filter(|r| text(r["body"].as_str().unwrap_or_default()) == body)
                .map(|r| PostedReview { html_url: str_of(r, "html_url") })
                .next_back()
                .or(found);
            if items.len() < 100 {
                return Ok(found);
            }
        }
        Err(instead("a pull request has more reviews than are read", &[], format!("{what} are more than are read")))
    }

    fn posted_comments(&self, full_name: &str, number: u64, review_id: u64) -> Result<Vec<ReviewComment>> {
        let what = format!("the comments of review {review_id} on pull request #{number} of {full_name}");
        let mut out = Vec::new();
        for page in 1..=MAX_PAGES {
            let items = comments_of(&self.json(&format!("/repos/{full_name}/pulls/{number}/reviews/{review_id}/comments?per_page=100&page={page}"), &what)?)?;
            let full = items.len() >= 100;
            out.extend(items);
            if !full {
                return Ok(out);
            }
        }
        Err(instead("a review's comments are more than are read ({})", &[&out.len()], format!("{what} are more than are read ({})", out.len())))
    }

    fn login(&self) -> Result<String> {
        let what = "whose the token is";
        let resp = self.send(Self::client()?.post(self.graphql_url()).json(&json!({"query": "query{viewer{login}}"})), "application/vnd.github+json", what)?;
        let v: Value = resp.json().with_context(|| format!("GitHub's answer about {what} could not be read"))?;
        v["data"]["viewer"]["login"].as_str().map(str::to_owned).ok_or_else(|| ours("GitHub did not say {}", &[&what]))
    }

    fn comments_since(&self, full_name: &str, since: chrono::DateTime<chrono::Utc>, tag: Option<&str>) -> Result<Heard> {
        let what = format!("the review comments of {full_name}");
        // Each page is asked for from the newest change of the one before: by
        // number, one edited meanwhile would move another off its page unseen.
        let (mut from, mut page) = (since, 1);
        let mut out: Vec<ReviewComment> = Vec::new();
        for n in 1..=MAX_PAGES {
            let at = from.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            let mut req = Self::client()?.get(self.url(&format!("/repos/{full_name}/pulls/comments?sort=updated&direction=asc&since={at}&per_page=100&page={page}")));
            if let (1, Some(tag)) = (n, tag) {
                req = req.header("If-None-Match", tag);
            }
            let resp = match self.send(req, "application/vnd.github+json", &what) {
                Err(e) if n == 1 && host_status(&e) == Some(304) => return Ok(Heard::Unchanged),
                other => other?,
            };
            let tag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_owned);
            let items = comments_of(&resp.json().with_context(|| format!("GitHub's answer about {what} could not be read"))?)?;
            let full = items.len() >= 100;
            // One second back: more may have been written in the last one's.
            let next = items.iter().map(|c| c.updated_at - chrono::Duration::seconds(1)).max();
            for c in items {
                out.retain(|o| o.id != c.id);
                out.push(c);
            }
            if !full {
                // The first answer's tag says nothing of further pages.
                return Ok(Heard::New(out, tag.filter(|_| n == 1)));
            }
            (from, page) = match next {
                Some(t) if t > from => (t, 1),
                _ => (from, page + 1),
            };
        }
        // Not all: the caller goes on from the newest of these. From nowhere,
        // it would read the same ones for ever.
        if from == since {
            return Err(instead("the review comments changed within one second are more than are read ({})", &[&out.len()], format!("{what} changed within one second are more than are read ({})", out.len())));
        }
        Ok(Heard::New(out, None))
    }

    fn comment(&self, full_name: &str, id: i64) -> Result<Option<ReviewComment>> {
        match self.json(&format!("/repos/{full_name}/pulls/comments/{id}"), &format!("review comment {id} of {full_name}")) {
            Ok(v) => comment_of(&v).map(Some),
            Err(e) if host_status(&e) == Some(404) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn thread(&self, full_name: &str, number: u64, root: i64) -> Result<Option<Thread>> {
        let (owner, name) = full_name.split_once('/').ok_or_else(|| instead("the repository's name is not owner/name", &[], format!("\"{full_name}\" is not owner/name")))?;
        let what = format!("the review threads of pull request #{number} of {full_name}");
        let mut after: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let body = json!({"query": THREADS_QUERY, "variables": {"owner": owner, "name": name, "number": number, "after": after}});
            let resp = self.send(Self::client()?.post(self.graphql_url()).json(&body), "application/vnd.github+json", &what)?;
            let v: Value = resp.json().with_context(|| format!("GitHub's answer about {what} could not be read"))?;
            match thread_of(&v, root)? {
                (Some(t), _) => return Ok(Some(t)),
                (None, None) => return Ok(None),
                (None, next) => after = next,
            }
        }
        Err(instead("pull request #{} has more review threads than are read", &[&number], format!("pull request #{number} of {full_name} has more review threads than are read")))
    }

    fn reply(&self, full_name: &str, number: u64, root: i64, body: &str) -> Result<ReviewComment> {
        if self.token.is_none() {
            return Err(ours("No GitHub token is set, so nothing can be posted: set REVIEWER_GITHUB_TOKEN (or GITHUB_TOKEN).", &[]));
        }
        let what = format!("a reply on pull request #{number} of {full_name}");
        let url = self.url(&format!("/repos/{full_name}/pulls/{number}/comments/{root}/replies"));
        let resp = self.send(Self::client()?.post(url).json(&json!({ "body": body })), "application/vnd.github+json", &what)?;
        comment_of(&resp.json().context("GitHub's answer to the posted reply could not be read")?)
    }

    fn set_status(&self, full_name: &str, sha: &str, status: &CommitStatus) -> Result<()> {
        if !crate::shared::git::is_commit_id(sha) {
            return Err(instead("not a full commit id, so no status can be set on it", &[], format!("\"{}\" is not a full commit id, so no status can be set on it.", sha.chars().take(80).collect::<String>())));
        }
        if self.token.is_none() {
            return Err(ours("No GitHub token is set, so no commit status can be set: set REVIEWER_GITHUB_TOKEN (or GITHUB_TOKEN).", &[]));
        }
        let what = format!("the status of commit {} of {full_name}", short_sha(sha));
        let url = self.url(&format!("/repos/{full_name}/statuses/{sha}"));
        match self.send(Self::client()?.post(url).json(&status_body(status)), "application/vnd.github+json", &what) {
            Ok(_) => Ok(()),
            Err(e) => Err(match e.downcast::<HostError>() {
                Ok(h) => status_refused(h, sha, full_name).into(),
                Err(e) => e,
            }),
        }
    }
}

/// A line comment as GitHub takes it, on the new side; one on several
/// lines names the first of them too.
fn comment_body(c: &InlineComment) -> Value {
    let mut v = json!({"path": c.path, "line": c.line, "side": "RIGHT", "body": c.body});
    if let Some(first) = c.start_line.filter(|first| *first < c.line) {
        v["start_line"] = first.into();
        v["start_side"] = "RIGHT".into();
    }
    v
}

#[cfg(test)]
mod tests {
    use super::super::threads::of_the_repository;
    use super::*;

    #[test]
    fn a_reply_and_its_thread_are_read_from_githubs_json() {
        let c = |more: Value| {
            let mut v = json!({"id": 3_000_000_001i64, "in_reply_to_id": 5, "pull_request_url": "https://api.github.com/repos/o/r/pulls/12", "path": "a.rs", "original_line": 7, "line": null, "body": "why?",
                "user": {"login": "ann", "type": "User"}, "author_association": "MEMBER", "html_url": "https://github.com/o/r/pull/12#discussion_r3000000001", "created_at": "2026-12-22T00:00:00Z", "updated_at": "2026-12-22T00:00:01Z"});
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            comment_of(&v)
        };
        let r = c(json!({})).unwrap();
        assert_eq!((r.id, r.in_reply_to, r.pull, r.line, of_the_repository(&r.association), r.author_is_bot), (3_000_000_001, Some(5), 12, Some(7), true, false));
        for other in [json!("CONTRIBUTOR"), Value::Null] {
            assert!(!of_the_repository(&c(json!({ "author_association": other })).unwrap().association));
        }
        assert!(c(json!({"user": {"login": "x[bot]", "type": "User"}})).unwrap().author_is_bot);
        assert!(c(json!({"user": null})).is_ok());
        assert!(c(json!({"pull_request_url": null})).is_err());
        let url = |id: i64| format!("https://github.com/o/r/pull/12#discussion_r{id}");
        let page = |resolved: Value, more: bool| {
            json!({"data": {"repository": {"pullRequest": {"reviewThreads": {"pageInfo": {"hasNextPage": more, "endCursor": "c"}, "nodes": [{"isResolved": resolved, "line": 9,
                "root": {"nodes": [{"url": url(5)}]}, "newest": {"nodes": [{"url": url(5), "body": "b", "author": {"login": "ann", "__typename": "User"}}, {"url": url(3_000_000_001), "body": "why?", "author": null}]}}]}}}}})
        };
        let (t, next) = thread_of(&page(json!(false), true), 5).unwrap();
        let t = t.unwrap();
        assert_eq!((t.resolved, t.line, t.messages[1].id, t.messages[1].author.as_str(), next.as_deref()), (false, Some(9), 3_000_000_001, "someone", Some("c")));
        assert_eq!(thread_of(&page(json!(false), false), 6).unwrap(), (None, None));
        // Not said, or refused: never taken for an open thread.
        assert!(thread_of(&page(Value::Null, false), 5).is_err());
        assert!(thread_of(&json!({"data": null, "errors": [{"message": "nope"}]}), 5).unwrap_err().to_string().ends_with("nope"));
        let at = |u: &str| GitHubApi { api_url: u.into(), token: None }.graphql_url();
        assert_eq!((at("https://api.github.com"), at("https://git.example.com/api/v3/")), ("https://api.github.com/graphql".into(), "https://git.example.com/api/graphql".into()));
    }

    /// GitHub's lists of review comments over HTTP: `n` of them, a second
    /// apart unless `at_once`, with a tag and a 304 for it; what was asked.
    fn listed(n: usize, at_once: bool) -> (GitHubApi, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use axum::extract::Query;
        use axum::http::{HeaderMap, StatusCode};
        use axum::response::IntoResponse;
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = asked.clone();
        let list = move |Query(q): Query<std::collections::HashMap<String, String>>, headers: HeaderMap| {
            let log = log.clone();
            async move {
                log.lock().unwrap().push(format!("{} p{}", q.get("since").cloned().unwrap_or_default(), q["page"]));
                if headers.get("if-none-match").is_some_and(|t| t == "\"t\"") {
                    return StatusCode::NOT_MODIFIED.into_response();
                }
                let start = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
                let since: chrono::DateTime<chrono::Utc> = q.get("since").map_or(start, |s| s.parse().unwrap());
                let all: Vec<Value> = (0..n)
                    .map(|i| (i, start + chrono::Duration::seconds(if at_once { 0 } else { i as i64 })))
                    .filter(|(_, at)| *at >= since)
                    .map(|(i, at)| json!({"id": i + 1, "pull_request_url": "https://api.github.com/repos/o/r/pulls/1", "path": "a.rs", "original_line": 1, "body": "b", "user": {"login": "ann", "type": "User"}, "author_association": "OWNER", "html_url": "https://github.com/x", "created_at": at, "updated_at": at}))
                    .collect();
                let page: usize = q["page"].parse().unwrap();
                ([("etag", "\"t\"")], axum::Json(all.into_iter().skip((page - 1) * 100).take(100).collect::<Vec<_>>())).into_response()
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
                let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(l.local_addr().unwrap()).unwrap();
                let app = axum::Router::new().route("/repos/o/r/pulls/comments", axum::routing::get(list.clone())).route("/repos/o/r/pulls/1/reviews/7/comments", axum::routing::get(list));
                axum::serve(l, app).await.unwrap();
            });
        });
        (GitHubApi { api_url: format!("http://{}", rx.recv().unwrap()), token: None }, asked)
    }

    #[test]
    fn comments_are_read_over_every_page_and_nothing_new_is_a_304() {
        let start = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let heard = |n: usize, at_once: bool, tag: Option<&str>| {
            let (host, asked) = listed(n, at_once);
            let got = host.comments_since("o/r", start, tag);
            let asked = asked.lock().unwrap().clone();
            (got, asked)
        };
        let ids = |h: Heard| match h {
            Heard::New(c, tag) => (c.iter().map(|c| c.id).collect::<Vec<_>>(), tag),
            Heard::Unchanged => panic!("unchanged"),
        };
        let all = |n: i64| (1..=n).collect::<Vec<_>>();
        // The tag asked with is known: nothing is new, in one request.
        let (h, asked) = heard(3, false, Some("\"t\""));
        assert_eq!((h.unwrap(), asked.len()), (Heard::Unchanged, 1));
        // One page, an old tag: its new tag.
        assert_eq!(ids(heard(3, false, Some("\"old\"")).0.unwrap()), (all(3), Some("\"t\"".into())));
        // More: each page goes on from the newest of the one before; one
        // page's tag says nothing of the others.
        let (h, asked) = heard(250, false, None);
        assert_eq!(ids(h.unwrap()), (all(250), None));
        assert_eq!(asked, ["2027-01-15T08:00:00Z p1", "2027-01-15T08:01:38Z p1", "2027-01-15T08:03:16Z p1"]);
        // All of one second: by number.
        assert_eq!(ids(heard(150, true, None).0.unwrap()).0, all(150));
        // More than are read: the caller goes on from the newest of these.
        let (some, tag) = ids(heard(1_500, false, None).0.unwrap());
        assert!(some.len() > 900 && some == all(some.len() as i64) && tag.is_none());
        // From which it could not go on: said, never as all there is.
        assert!(heard(1_001, true, None).0.unwrap_err().to_string().contains("more than are read"));
        assert_eq!(listed(230, false).0.posted_comments("o/r", 1, 7).unwrap().len(), 230);
        assert!(listed(1_001, false).0.posted_comments("o/r", 1, 7).unwrap_err().to_string().contains("more than are read"));
    }

    #[test]
    fn a_comment_on_several_lines_names_the_first_and_one_on_a_line_does_not() {
        let c = |start_line, line| comment_body(&InlineComment { path: "a.ts".into(), start_line, line, body: "b".into() });
        let one = json!({"path": "a.ts", "line": 7, "side": "RIGHT", "body": "b"});
        assert_eq!((c(None, 7), c(Some(7), 7)), (one.clone(), one));
        assert_eq!(c(Some(5), 7), json!({"path": "a.ts", "start_line": 5, "start_side": "RIGHT", "line": 7, "side": "RIGHT", "body": "b"}));
    }

    #[test]
    fn the_rate_limit_is_read_from_the_headers_or_not_at_all() {
        use reqwest::header::{HeaderMap, HeaderValue};
        let mut h = HeaderMap::new();
        assert_eq!(rate_limit_of(&h), None);
        h.insert("x-ratelimit-remaining", HeaderValue::from_static("4987"));
        h.insert("x-ratelimit-limit", HeaderValue::from_static("5000"));
        h.insert("x-ratelimit-reset", HeaderValue::from_static("1798000000"));
        let r = rate_limit_of(&h).unwrap();
        assert_eq!((r.remaining, r.limit, r.resets_at.map(|t| t.timestamp())), (4987, Some(5000), Some(1_798_000_000)));
        h.insert("x-ratelimit-remaining", HeaderValue::from_static("many"));
        assert_eq!(rate_limit_of(&h), None);
    }

    #[test]
    fn an_older_answer_never_overwrites_a_newer_rate_limit() {
        let at = |remaining: u64, reset: Option<i64>| RateLimit { remaining, limit: Some(5000), resets_at: reset.and_then(|r| chrono::DateTime::from_timestamp(r, 0)), seen_at: chrono::Utc::now() };
        assert!(replaces(None, &at(10, Some(100))));
        // The same window: only a lower remaining is newer.
        assert!(replaces(Some(&at(10, Some(100))), &at(9, Some(100))));
        assert!(!replaces(Some(&at(9, Some(100))), &at(10, Some(100))));
        // A new window replaces; an answer from the window before does not.
        assert!(replaces(Some(&at(1, Some(100))), &at(4999, Some(200))));
        assert!(!replaces(Some(&at(4999, Some(200))), &at(1, Some(100))));
        // No reset time: the one seen later.
        let old = at(5, None);
        assert!(replaces(Some(&old), &at(6, None)));
    }

    #[test]
    fn a_repository_is_owner_slash_name_or_its_github_address_and_nothing_else() {
        for (input, want) in [
            ("leixdd/code-review-harness", "leixdd/code-review-harness"),
            (" https://github.com/leixdd/code-review-harness ", "leixdd/code-review-harness"),
            ("https://github.com/leixdd/code-review-harness/", "leixdd/code-review-harness"),
            ("https://github.com/leixdd/code-review-harness.git", "leixdd/code-review-harness"),
            ("a_b/c.d-e", "a_b/c.d-e"),
        ] {
            assert_eq!(parse_repo(input).unwrap(), want, "{input}");
        }
        for bad in [
            "",
            "leixdd",
            "leixdd/",
            "/x",
            "a/b/c",
            "../etc",
            "a/..",
            "a/.",
            "a/b..c",
            "http://github.com/a/b",
            "https://gitlab.com/a/b",
            "https://github.com/a/b/pull/1",
            "a b/c",
            "a/b?x=1",
            "a/b#1",
            "a/%2e%2e",
            "git@github.com:a/b.git",
        ] {
            assert!(parse_repo(bad).is_err(), "{bad}");
        }
        assert!(parse_repo("x").unwrap_err().to_string().contains("owner/name"));
    }

    #[test]
    fn a_pull_request_is_owner_slash_name_hash_number_or_its_address() {
        for (input, want) in [
            ("leixdd/code-review-harness#12", ("leixdd/code-review-harness", 12)),
            ("https://github.com/leixdd/code-review-harness/pull/12", ("leixdd/code-review-harness", 12)),
            ("https://github.com/leixdd/code-review-harness/pull/12/files", ("leixdd/code-review-harness", 12)),
            ("https://github.com/a/b/pull/7#discussion_r1", ("a/b", 7)),
        ] {
            let (repo, n) = parse_pull(input).unwrap();
            assert_eq!((repo.as_str(), n), want, "{input}");
        }
        for bad in ["a/b", "a/b#", "a/b#0", "a/b#-1", "a/b#1x", "a/b#+1", "#3", "../x#3", "https://github.com/a/b/issues/3", "https://github.com/a/b/pull/", "a/b/c#1"] {
            assert!(parse_pull(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_token_comes_from_the_environment_first_then_the_gh_login() {
        let env = |vars: &'static [(&'static str, &'static str)]| move |name: &str| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string());
        let gh_called = std::cell::Cell::new(false);
        let gh = || {
            gh_called.set(true);
            Some("gho_cli\n".to_string())
        };
        let no_gh = || None;
        let all = env(&[("REVIEWER_GITHUB_TOKEN", "r"), ("GITHUB_TOKEN", "g"), ("GH_TOKEN", "h")]);
        assert_eq!(resolve_token_with(&all, &no_gh), Some(("r".into(), TokenSource::Environment)));
        assert_eq!(resolve_token_with(&env(&[("REVIEWER_GITHUB_TOKEN", "  "), ("GITHUB_TOKEN", "g"), ("GH_TOKEN", "h")]), &no_gh), Some(("g".into(), TokenSource::Environment)));
        assert_eq!(resolve_token_with(&env(&[("GH_TOKEN", "h")]), &no_gh), Some(("h".into(), TokenSource::Environment)));
        assert_eq!(resolve_token_with(&env(&[]), &gh), Some(("gho_cli".into(), TokenSource::GhCli)));
        assert_eq!(resolve_token_with(&env(&[]), &no_gh), None);
        assert_eq!(resolve_token_with(&env(&[]), &|| Some(" \n".into())), None);
        // gh is asked only when no variable is set.
        gh_called.set(false);
        let _ = resolve_token_with(&env(&[("GITHUB_TOKEN", "g")]), &gh);
        assert!(!gh_called.get());
        assert_eq!(serde_json::to_string(&TokenSource::GhCli).unwrap(), "\"gh\"");
    }

    #[test]
    fn a_pull_request_is_read_from_githubs_json_and_paths_are_encoded() {
        let v: Value = serde_json::from_str(
            r#"{"number": 5, "title": "Add x", "user": {"login": "ann"}, "draft": true, "html_url": "https://github.com/a/b/pull/5",
                "head": {"sha": "abc", "ref": "feat"}, "base": {"ref": "main"}, "created_at": "2026-12-20T10:00:00Z", "updated_at": "2026-12-21T09:30:00Z"}"#,
        )
        .unwrap();
        let p = pull_of(&v).unwrap();
        assert_eq!((p.number, p.author.as_str(), p.draft, p.head_sha.as_str(), p.base_ref.as_str(), p.head_ref.as_str()), (5, "ann", true, "abc", "main", "feat"));
        assert_eq!(p.created_at.to_rfc3339(), "2026-12-20T10:00:00+00:00");
        // One pull request asked for by its number: only while it is open.
        let with = |state: &str| {
            let mut v = v.clone();
            v["state"] = state.into();
            open_pull_of(&v)
        };
        assert_eq!(with("open").unwrap().unwrap().number, 5);
        assert!(with("closed").unwrap().is_none());
        assert!(open_pull_of(&v).is_err(), "an answer that does not say is no yes");
        assert_eq!(encode_path(".reviewer/guidelines.md"), ".reviewer/guidelines.md");
        assert_eq!(encode("release/1.0 x"), "release%2F1.0%20x");
        let api = GitHubApi { api_url: DEFAULT_API_URL.into(), token: Some("ghp_secret".into()) };
        // A tree: blobs only, a link and a submodule left out, truncation said.
        let t: Value = serde_json::from_str(
            r#"{"sha": "abc", "truncated": true, "tree": [
                {"path": "src", "mode": "040000", "type": "tree", "sha": "t1"},
                {"path": "src/a.rs", "mode": "100644", "type": "blob", "sha": "b1", "size": 120},
                {"path": "link", "mode": "120000", "type": "blob", "sha": "b2", "size": 5},
                {"path": "vendor/sub", "mode": "160000", "type": "commit", "sha": "c1"},
                {"path": "no-size.rs", "mode": "100644", "type": "blob", "sha": "b3"}]}"#,
        )
        .unwrap();
        let tree = tree_of(&t).unwrap();
        assert_eq!(tree.files, [FileEntry { path: "src/a.rs".into(), blob: Some("b1".into()), size: 120 }]);
        assert!(tree.truncated && tree_of(&serde_json::json!({"message": "x"})).is_err());
        assert!(!format!("{api:?}").contains("ghp_secret"));
    }

    #[test]
    fn a_pull_requests_state_and_a_reviews_reactions_are_read_as_counts_only() {
        let open = serde_json::json!({"state": "open", "merged": false, "merged_at": null, "head": {"sha": "abc"}});
        assert_eq!(pull_state_of(&open).unwrap(), PullState { state: PullStatus::Open, head_sha: "abc".into(), closed_at: None });
        let merged = serde_json::json!({"state": "closed", "merged": true, "merged_at": "2026-12-21T10:00:00Z", "closed_at": "2026-12-21T10:00:00Z", "head": {"sha": "def"}});
        let m = pull_state_of(&merged).unwrap();
        assert_eq!((m.state, m.closed_at.map(|t| t.to_rfc3339())), (PullStatus::Merged, Some("2026-12-21T10:00:00+00:00".to_string())));
        // Closed without merging, as GitHub answers it: merged false, merged_at null.
        let closed = serde_json::json!({"state": "closed", "merged": false, "merged_at": null, "closed_at": "2026-12-21T11:00:00Z", "head": {"sha": "def"}});
        assert_eq!(pull_state_of(&closed).unwrap().state, PullStatus::Closed);
        assert!(pull_state_of(&serde_json::json!({"message": "Not Found"})).is_err());
        assert!(pull_state_of(&serde_json::json!({"state": "open"})).is_err());
        // An unknown word read back is Unknown, never one of the three.
        assert_eq!(serde_json::from_value::<PullStatus>(serde_json::json!("draft")).unwrap(), PullStatus::Unknown);
        assert_eq!((PullStatus::parse("merged"), PullStatus::parse("merge")), (PullStatus::Merged, PullStatus::Unknown));
        // GitHub's shape: after new commits a comment's `line` is null and
        // its place is kept only in `original_line`.
        let comments = serde_json::json!([
            {"pull_request_review_id": 6443614137u64, "id": 5003910267u64, "path": "a.ts", "commit_id": "c2", "original_commit_id": "c1", "line": null, "original_line": 3, "position": 1, "original_position": 5,
             "body": "IGNORED", "user": {"login": "ann"}, "reactions": {"url": "u", "total_count": 8, "+1": 2, "-1": 1, "laugh": 0, "heart": 5, "hooray": 0, "confused": 0, "rocket": 0, "eyes": 0}},
            {"pull_request_review_id": 6443614137u64, "path": "b.ts", "line": 7, "reactions": {"+1": 0, "-1": 0}},
            {"path": "c.ts", "line": 9, "original_line": null, "reactions": {"+1": 1, "-1": 0}}]);
        let got = review_comments_of(&comments).unwrap();
        assert_eq!(got, [
            CommentReactions { review_id: Some(6443614137), path: "a.ts".into(), line: Some(3), up: 2, down: 1 },
            CommentReactions { review_id: Some(6443614137), path: "b.ts".into(), line: Some(7), up: 0, down: 0 },
            CommentReactions { review_id: None, path: "c.ts".into(), line: Some(9), up: 1, down: 0 },
        ]);
        assert!(!format!("{got:?}").contains("ann") && !format!("{got:?}").contains("IGNORED"));
        // No reaction summary: not read as zero.
        assert!(review_comments_of(&serde_json::json!([{"path": "a.ts", "line": 1}])).is_err());
    }

    #[test]
    fn a_status_is_sent_within_githubs_limits_and_a_refusal_names_the_permission() {
        use crate::shared::merge_check::{CheckState, CONTEXT};
        let s = |target_url| CommitStatus { state: CheckState::Failure, context: CONTEXT.into(), description: "x".repeat(200), target_url };
        let b = status_body(&s(None));
        assert_eq!((b["state"].as_str(), b["context"].as_str(), b["description"].as_str().unwrap().len()), (Some("failure"), Some("reviewer"), 140));
        assert!(b.get("target_url").is_none());
        assert_eq!(status_body(&s(Some("https://github.com/a/b/pull/1#r".into())))["target_url"], "https://github.com/a/b/pull/1#r");
        let refused = |status, message: &str| status_refused(HostError { status, message: message.into(), rate_limited: message.contains("rate limit"), retry_after: None }, &"a".repeat(40), "a/b").message;
        assert!(refused(403, "GitHub refused access to x (403)").contains("Commit statuses: Read and write"));
        assert!(refused(404, "GitHub has no x").contains("or the commit is not there"));
        assert_eq!(refused(403, "GitHub's rate limit was reached (403); try again."), "GitHub's rate limit was reached (403); try again.");
        // Checked before anything is sent.
        let api = |token: Option<&str>| GitHubApi { api_url: "http://127.0.0.1:9".into(), token: token.map(str::to_string) };
        assert!(api(Some("t")).set_status("a/b", "main", &s(None)).unwrap_err().to_string().contains("not a full commit id"));
        assert!(api(None).set_status("a/b", &"a".repeat(40), &s(None)).unwrap_err().to_string().contains("No GitHub token"));
    }

    #[test]
    fn a_comparison_is_read_by_its_status_and_a_revision_that_could_be_an_option_is_refused() {
        assert_eq!(comparison_status(&serde_json::json!({"status": "ahead", "ahead_by": 2})).unwrap(), "ahead");
        assert_eq!(comparison_status(&serde_json::json!({"status": "diverged"})).unwrap(), "diverged");
        assert!(comparison_status(&serde_json::json!({"status": "weird"})).is_err());
        assert!(comparison_status(&serde_json::json!({"message": "Not Found"})).is_err());
        assert_eq!(merge_base_of(&serde_json::json!({"status": "ahead", "merge_base_commit": {"sha": "abc"}})).unwrap(), "abc");
        assert!(merge_base_of(&serde_json::json!({"status": "ahead"})).is_err());
        // Checked before anything is sent: the address is never reached.
        let api = GitHubApi { api_url: "http://127.0.0.1:9".into(), token: None };
        assert!(api.compare("a/b", "--upload-pack=x", "abc").is_err());
        assert!(api.compare("a/b", "abc", "-x").unwrap_err().to_string().contains("-x"));
    }
}
