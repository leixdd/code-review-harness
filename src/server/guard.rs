//! The guard around every `/api` route (layer 6; decision 0036): who a
//! request comes from, and whether they may. It is applied once, around the
//! router with every module's routes in it, so no route is reached without
//! it. Denied by default: a route its module does not declare
//! (`Module.routes`) is refused whoever asks.
//!
//! For each request, in this order: the health check passes; so does a
//! route that takes signed requests (`Need::Signed`, decision 0040), whose
//! handler checks the signature: who is signed in, the machine and the page
//! it comes from say nothing about it, and it is told none of them; with no
//! account yet, the request must come straight from this machine (`local`);
//! a page of another site may not write or listen (`same_origin`); then the
//! role the route needs. A successful write is entered in the audit log,
//! with the names its handler noted. A write runs in a task of its own, so
//! a client that goes away can neither stop it half-way nor keep it out of
//! the log.

use crate::platform::log;
use super::access::{Actor, ClientAddress, Log, Need, Note, Route, Until};
use super::http::ApiError;
use crate::modules::accounts::{self, AccountsState, Caller, NewEntry, Via, FIRST_ADMIN};
use anyhow::{bail, Result};
use axum::extract::{ConnectInfo, MatchedPath, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

/// How the server is reached, as its operator says; never guessed from a
/// request.
#[derive(Debug, Clone, Default)]
pub struct Front {
    /// `REVIEWER_PUBLIC_URL`: the address people open (`https://reviews.example.com`).
    pub public_url: Option<PublicUrl>,
    /// `REVIEWER_BEHIND_PROXY`: a proxy of ours is in front and adds the
    /// caller's address as the last of `X-Forwarded-For`.
    pub behind_proxy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicUrl {
    /// `https://reviews.example.com`, as a browser writes `Origin`.
    pub origin: String,
    pub https: bool,
}

impl PublicUrl {
    pub fn parse(s: &str) -> Result<PublicUrl> {
        let url = reqwest::Url::parse(s.trim()).map_err(|e| anyhow::anyhow!("REVIEWER_PUBLIC_URL / --public-url is not an address ({e}): give it as https://reviews.example.com"))?;
        if !matches!(url.scheme(), "http" | "https") || url.path() != "/" || url.query().is_some() || url.fragment().is_some() || !url.username().is_empty() || url.password().is_some() {
            bail!("REVIEWER_PUBLIC_URL / --public-url must be only a scheme and a host, as https://reviews.example.com (the server cannot be under a path)");
        }
        Ok(PublicUrl { origin: url.origin().ascii_serialization(), https: url.scheme() == "https" })
    }
}

/// Who opens the door.
#[derive(Clone)]
pub enum Door {
    Accounts(Arc<AccountsState>),
    /// Tests only: everyone is this role (`None`: nobody is signed in).
    #[cfg(test)]
    As(Option<super::access::Role>),
}

/// The guard: the door, how the server is reached, and what every route
/// needs.
#[derive(Clone)]
pub struct Guard {
    door: Door,
    front: Front,
    /// By full path as registered (`/api/reviews/{id}`).
    routes: Arc<HashMap<String, Vec<Route>>>,
}

pub const HEALTH: &str = "/api/health";
const EVENTS: &str = "/api/events";

impl Guard {
    pub fn new(door: Door, front: Front, routes: impl IntoIterator<Item = Route>) -> Guard {
        let mut by_path: HashMap<String, Vec<Route>> = HashMap::new();
        for r in routes {
            by_path.entry(format!("/api{}", r.path)).or_default().push(r);
        }
        Guard { door, front, routes: Arc::new(by_path) }
    }

    /// What the route needs; an error is the refusal of one that may not be
    /// called at all. `HEAD` is a `GET` without its body.
    fn declared(&self, path: &str, method: &Method) -> Result<Route, Response> {
        let undeclared = || {
            log::error("request.undeclared", "refused: the route does not declare the role it needs (Module.routes)").route(path).write();
            ApiError::new(StatusCode::FORBIDDEN, "This route does not say which role it needs, so it is refused.").into_response()
        };
        let Some(all) = self.routes.get(path) else { return Err(undeclared()) };
        let method = if method == Method::HEAD { "GET" } else { method.as_str() };
        if let Some(r) = all.iter().find(|r| r.method == method) {
            return Ok(*r);
        }
        // Answered here and not by the router, which might know the method.
        let mut res = ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "This route does not take this method.").into_response();
        if let Ok(v) = HeaderValue::from_str(&all.iter().map(|r| r.method).collect::<Vec<_>>().join(", ")) {
            res.headers_mut().insert(header::ALLOW, v);
        }
        Err(res)
    }
}

fn refused(sentence: impl Into<String>) -> Response {
    ApiError::new(StatusCode::FORBIDDEN, sentence).into_response()
}

fn sign_in_first() -> Response {
    let mut res = ApiError::new(StatusCode::UNAUTHORIZED, "Sign in first.").into_response();
    res.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    res
}

/// Host and port of `Host`, or of the request's own address (HTTP/2).
fn host(headers: &HeaderMap, uri: &Uri) -> Option<String> {
    let given = headers.get(header::HOST).map(|h| h.to_str().ok().map(str::to_owned)).unwrap_or_else(|| uri.authority().map(|a| a.to_string()));
    given.map(|h| h.to_ascii_lowercase()).filter(|h| !h.is_empty())
}

/// `localhost`, `127.x.x.x` or `[::1]`, any port.
fn is_loopback_host(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some((name, rest)) if rest.is_empty() || rest.starts_with(':') => name,
            _ => return false,
        },
        None => host.split(':').next().unwrap_or(""),
    };
    name == "localhost" || name.parse::<IpAddr>().is_ok_and(|a| a.is_loopback())
}

/// With no account, only requests made on this machine to this machine are
/// answered. A page of another site can point its own name at 127.0.0.1
/// (DNS rebinding): then `Host` is that name. A proxy in front would open
/// the server to whoever reaches the proxy, and may itself connect from
/// this machine and send `Host: 127.0.0.1`: its headers give it away.
/// Those headers are only ever a reason to refuse. A proxy that adds none
/// of them cannot be told from a program here (docs/deploying.md).
fn local(peer: Option<IpAddr>, headers: &HeaderMap, uri: &Uri) -> Result<(), String> {
    // Not known counts as elsewhere.
    if !peer.is_some_and(|p| p.to_canonical().is_loopback()) {
        return Err(format!("This server has no account yet, so it answers only its own machine. {FIRST_ADMIN}"));
    }
    if !host(headers, uri).is_some_and(|h| is_loopback_host(&h)) {
        return Err(format!("This server has no account yet, so it answers only when it is opened as localhost or 127.0.0.1. {FIRST_ADMIN}"));
    }
    if headers.keys().map(|h| h.as_str()).any(|h| h.starts_with("x-forwarded") || ["forwarded", "x-real-ip", "via"].contains(&h)) {
        return Err(format!("This request came through a proxy, and this server has no account yet, so it does not answer it. {FIRST_ADMIN}"));
    }
    Ok(())
}

/// Whether a browser sent this from our own page. A browser says so itself
/// (`Sec-Fetch-Site`, and `Origin` on every write and WebSocket), and a page
/// cannot change either; a client that sends neither is no browser, so no
/// other site can be steering it.
fn same_origin(headers: &HeaderMap, uri: &Uri, front: &Front) -> bool {
    let text = |name: header::HeaderName| headers.get(name).map(|v| v.to_str().unwrap_or("?").to_ascii_lowercase());
    if let Some(site) = text(header::HeaderName::from_static("sec-fetch-site")) {
        // "same-site" is another port or a sister host: not us.
        if site != "same-origin" && site != "none" {
            return false;
        }
    }
    let Some(origin) = text(header::ORIGIN) else { return true };
    if front.public_url.as_ref().is_some_and(|p| p.origin == origin) {
        return true;
    }
    let Some((scheme, at)) = origin.split_once("://") else { return false };
    let port = match scheme {
        "http" => ":80",
        "https" => ":443",
        _ => return false,
    };
    host(headers, uri).is_some_and(|h| h.strip_suffix(port).unwrap_or(&h) == at)
}

/// The caller's address: the connection's, or, with a proxy of ours in
/// front, the one it added last (what comes before it, anyone can write).
fn client_address(peer: Option<IpAddr>, headers: &HeaderMap, front: &Front) -> IpAddr {
    let peer = peer.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let told = || {
        let last = headers.get_all("x-forwarded-for").iter().next_back()?.to_str().ok()?.rsplit(',').next()?.trim();
        last.parse::<IpAddr>().ok().or_else(|| last.parse::<SocketAddr>().ok().map(|a| a.ip()))
    };
    if front.behind_proxy { told().unwrap_or(peer) } else { peer }.to_canonical()
}

/// Whether the router found no route: then its fallback (which `/api/`
/// itself also gets) answers 404.
fn no_route(path: Option<&str>) -> bool {
    path.is_none_or(|p| p == "/api/" || p.contains("{*__private__axum"))
}

/// One line for each request, at debug: the route as declared, never the
/// path or the query asked for.
pub async fn told(req: Request, next: Next) -> Response {
    if !log::on(log::Level::Debug) {
        return next.run(req).await;
    }
    let api = req.uri().path().starts_with("/api");
    let matched = req.extensions().get::<MatchedPath>().map(|p| p.as_str().to_owned()).filter(|p| !no_route(Some(p)));
    let line = log::debug("http.request", "a request was answered").one_of("method", req.method().as_str(), &["GET", "HEAD", "POST", "PUT", "DELETE", "OPTIONS", "PATCH"]);
    let line = match &matched {
        Some(pattern) => line.route(pattern),
        None => line.word("route", if api { "(none)" } else { "(file)" }),
    };
    let began = std::time::Instant::now();
    let res = next.run(req).await;
    line.count("status", res.status().as_u16()).secs(began.elapsed().as_secs_f64()).write();
    res
}

pub async fn check(State(guard): State<Guard>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if path != "/api" && !path.starts_with("/api/") {
        return next.run(req).await;
    }
    let mut res = checked(guard, req, next).await;
    // Answers are one person's: no cache keeps them.
    res.headers_mut().entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    res
}

async fn checked(guard: Guard, mut req: Request, next: Next) -> Response {
    let matched = req.extensions().get::<MatchedPath>().map(|p| p.as_str().to_owned());
    let route = if no_route(matched.as_deref()) { None } else { Some(guard.declared(matched.as_deref().unwrap_or(""), req.method())) };
    if matched.as_deref() == Some(HEALTH) {
        return match route {
            Some(Err(no)) => no,
            _ => next.run(req).await,
        };
    }
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    if matches!(route, Some(Ok(Route { need: Need::Signed, .. }))) {
        let address = client_address(peer, req.headers(), &guard.front);
        req.extensions_mut().insert(ClientAddress(address));
        return next.run(req).await;
    }
    let write = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);

    let (actor, caller) = match &guard.door {
        #[cfg(test)]
        Door::As(role) => (role.map(|role| Actor { role, ..Actor::local() }), None),
        Door::Accounts(accounts) => {
            let needed = match accounts::sign_in_needed(accounts).await {
                Ok(n) => n,
                // Not known: nobody gets in.
                Err(e) => return ApiError::internal("checking the sign-in", e).into_response(),
            };
            if !needed {
                if let Err(why) = local(peer, req.headers(), req.uri()) {
                    return refused(why);
                }
            }
            // A bearer token is sent by a program on purpose; a cookie, and
            // being on this machine, are what another site could borrow.
            let borrowed = !needed || !req.headers().contains_key(header::AUTHORIZATION);
            if borrowed && (write || matched.as_deref() == Some(EVENTS)) && !same_origin(req.headers(), req.uri(), &guard.front) {
                return refused("This request came from a page of another site, so it is refused. Behind a proxy, set REVIEWER_PUBLIC_URL to the address people open.");
            }
            if !needed {
                (Some(Actor::local()), None)
            } else {
                match accounts::identify(accounts, req.headers()).await {
                    Ok(Some(c)) => (Some(Actor { id: Some(c.id), name: c.name.clone(), role: c.role }), Some(c)),
                    Ok(None) => (None, None),
                    Err(e) => return ApiError::internal("checking the sign-in", e).into_response(),
                }
            }
        }
    };

    let open = matches!(route, Some(Ok(Route { need: Need::Open, .. })));
    // Without a sign-in nothing else is said, not even which routes exist.
    if actor.is_none() && !open {
        return sign_in_first();
    }
    let route = match route {
        None => return next.run(req).await,
        Some(Err(no)) => return no,
        Some(Ok(r)) => r,
    };
    if let (Need::Role(needs), Some(a)) = (route.need, &actor) {
        if a.role < needs {
            return refused(format!("This needs {}: {} is {}.", if needs == super::access::Role::Admin { "an admin" } else { "a reviewer or an admin" }, a.name, a.role.a()));
        }
    }

    let address = client_address(peer, req.headers(), &guard.front);
    let note = Note::default();
    let told = req.uri().path().trim_start_matches("/api/").to_string();
    let ext = req.extensions_mut();
    ext.insert(ClientAddress(address));
    ext.insert(note.clone());
    if let Some(c) = &caller {
        ext.insert(c.clone());
    }
    if let Some(a) = actor {
        ext.insert(a);
    }
    #[allow(irrefutable_let_patterns)] // Refutable in tests, which have another door.
    if let Door::Accounts(accounts) = &guard.door {
        let (accounts, caller) = (accounts.clone(), caller.clone());
        ext.insert(Until(Arc::new(move || {
            let (accounts, caller) = (accounts.clone(), caller.clone());
            Box::pin(async move { accounts::ended(&accounts, caller).await })
        })));
    }
    if !write {
        return next.run(req).await;
    }
    let work = tokio::spawn(async move {
        let res = next.run(req).await;
        if let Log::As(action) = route.log {
            let noted = note.read();
            if noted.happened.unwrap_or(res.status().is_success()) {
                #[allow(irrefutable_let_patterns)]
                if let Door::Accounts(accounts) = &guard.door {
                    accounts::record(accounts, entry(action, caller.as_ref(), noted.target.unwrap_or(told), noted.detail.unwrap_or_default())).await;
                }
            }
        }
        res
    });
    work.await.unwrap_or_else(|e| ApiError::internal("the request", e).into_response())
}

fn entry(action: &str, caller: Option<&Caller>, target: String, detail: String) -> NewEntry {
    let base = NewEntry { how: "open", action: action.into(), target, detail, ..NewEntry::default() };
    let Some(c) = caller else { return base };
    let (how, token_name) = match &c.via {
        Via::Session(_) => ("session", None),
        Via::Token { name, .. } => ("token", Some(name.clone())),
    };
    NewEntry { actor_id: Some(c.id), actor_name: Some(c.name.clone()), how, token_name, ..base }
}

/// Why the server does not start: it would be open to others with no
/// account to sign in with.
pub fn may_listen(at: SocketAddr, front: &Front, any_account: bool) -> Result<()> {
    if any_account {
        return Ok(());
    }
    if !at.ip().to_canonical().is_loopback() {
        bail!("this server has no account yet, and {at} can be reached from other machines, so it does not start. {FIRST_ADMIN} Or listen on 127.0.0.1 (REVIEWER_BIND)");
    }
    if front.public_url.is_some() || front.behind_proxy {
        bail!("this server has no account yet, and REVIEWER_PUBLIC_URL or REVIEWER_BEHIND_PROXY says others reach it through a proxy, so it does not start. {FIRST_ADMIN}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(list: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in list {
            h.append(*k, v.parse().unwrap());
        }
        h
    }
    fn uri() -> Uri {
        Uri::from_static("/api/reviews")
    }

    #[test]
    fn without_accounts_only_this_machine_by_its_own_name_is_answered() {
        let here: Option<IpAddr> = Some("127.0.0.1".parse().unwrap());
        for good in ["127.0.0.1:8090", "localhost", "LOCALHOST:8090", "[::1]:8090", "127.8.8.8"] {
            assert!(local(here, &headers(&[("host", good)]), &uri()).is_ok(), "{good}");
        }
        // DNS rebinding, and names that only look like ours.
        for bad in ["evil.example:8090", "localhost.evil.example", "127.0.0.1.evil.example", "192.168.1.4:8090", "0.0.0.0:8090", "[2001:db8::1]:8090", "[::1].evil.example.", ""] {
            assert!(local(here, &headers(&[("host", bad)]), &uri()).is_err(), "{bad}");
        }
        assert!(local(here, &HeaderMap::new(), &uri()).is_err());
        // A proxy on this machine that sends the server its inside name, as
        // nginx does by default: any header of its own gives it away.
        for h in ["x-forwarded-for", "x-forwarded-host", "x-forwarded-proto", "x-forwarded-port", "x-forwarded-server", "x-real-ip", "forwarded", "via"] {
            assert!(local(here, &headers(&[("host", "127.0.0.1:8090"), (h, "1")]), &uri()).unwrap_err().contains("proxy"), "{h}");
        }
        // The connection itself must come from this machine.
        let ours = headers(&[("host", "127.0.0.1:8090")]);
        for (peer, good) in [("127.0.0.1", true), ("::1", true), ("::ffff:127.0.0.1", true), ("192.168.1.9", false), ("::ffff:192.168.1.9", false), ("2001:db8::1", false)] {
            assert_eq!(local(Some(peer.parse().unwrap()), &ours, &uri()).is_ok(), good, "{peer}");
        }
        assert!(local(None, &ours, &uri()).is_err());
    }

    #[test]
    fn a_page_of_another_site_is_told_apart() {
        let none = Front::default();
        let ok = |list: &[(&'static str, &str)], front: &Front| same_origin(&headers(list), &uri(), front);
        // No browser.
        assert!(ok(&[("host", "127.0.0.1:8090")], &none));
        assert!(ok(&[("host", "127.0.0.1:8090"), ("origin", "http://127.0.0.1:8090"), ("sec-fetch-site", "same-origin")], &none));
        assert!(ok(&[("host", "reviews.example.com"), ("origin", "https://reviews.example.com")], &none));
        assert!(ok(&[("host", "reviews.example.com:443"), ("origin", "https://reviews.example.com")], &none));
        for bad in [
            &[("host", "127.0.0.1:8090"), ("origin", "https://evil.example")][..],
            &[("host", "127.0.0.1:8090"), ("origin", "http://127.0.0.1:3000")],
            &[("host", "127.0.0.1:8090"), ("origin", "null")],
            &[("host", "127.0.0.1:8090"), ("sec-fetch-site", "cross-site")],
            &[("host", "127.0.0.1:8090"), ("sec-fetch-site", "same-site")],
            &[("host", "127.0.0.1:8090"), ("origin", "http://127.0.0.1:8090"), ("sec-fetch-site", "cross-site")],
            &[("origin", "http://127.0.0.1:8090")],
        ] {
            assert!(!ok(bad, &none), "{bad:?}");
        }
        // A proxy that gives the server its inside name: the configured address counts.
        let proxied = [("host", "127.0.0.1:8090"), ("origin", "https://reviews.example.com"), ("sec-fetch-site", "same-origin")];
        assert!(!ok(&proxied, &none));
        assert!(ok(&proxied, &Front { public_url: Some(PublicUrl::parse("https://reviews.example.com/").unwrap()), behind_proxy: true }));
    }

    #[test]
    fn a_forwarded_address_counts_only_when_configured_and_only_the_last() {
        let h = headers(&[("x-forwarded-for", "10.0.0.1, 198.51.100.7")]);
        let peer = Some("127.0.0.1".parse().unwrap());
        let of = |behind_proxy| client_address(peer, &h, &Front { public_url: None, behind_proxy }).to_string();
        assert_eq!((of(false).as_str(), of(true).as_str()), ("127.0.0.1", "198.51.100.7"));
        let two = headers(&[("x-forwarded-for", "10.0.0.1"), ("x-forwarded-for", "198.51.100.8")]);
        assert_eq!(client_address(peer, &two, &Front { public_url: None, behind_proxy: true }).to_string(), "198.51.100.8");
    }

    #[test]
    fn a_public_address_is_a_scheme_and_a_host() {
        assert_eq!(PublicUrl::parse("https://Reviews.example.com").unwrap(), PublicUrl { origin: "https://reviews.example.com".into(), https: true });
        assert_eq!(PublicUrl::parse("http://box:8090/").unwrap().origin, "http://box:8090");
        for bad in ["reviews.example.com", "ftp://x", "https://x/reviewer", "https://a:b@x", "https://x/?a"] {
            assert!(PublicUrl::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn without_an_account_only_a_loopback_address_may_listen() {
        let none = Front::default();
        for a in ["127.0.0.1:1", "[::1]:1"] {
            assert!(may_listen(a.parse().unwrap(), &none, false).is_ok());
        }
        for a in ["0.0.0.0:8090", "[::]:8090", "192.168.1.4:8090"] {
            let why = may_listen(a.parse().unwrap(), &none, false).unwrap_err().to_string();
            assert!(why.contains("reviewer-server account add <name> --role admin"), "{why}");
            assert!(may_listen(a.parse().unwrap(), &none, true).is_ok());
        }
        assert!(may_listen("127.0.0.1:1".parse().unwrap(), &Front { public_url: None, behind_proxy: true }, false).is_err());
    }
}
