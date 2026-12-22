//! Who may do what, as every module sees it (layer 4, below the modules;
//! decision 0036): the three roles, the person a request comes from
//! (`Actor`), what each route needs (`Route`, declared in the module's
//! `MODULE.routes`), and what a handler can add to the audit log (`Note`).
//!
//! A module never asks who is signed in and never imports the accounts
//! module: the shell's guard (`server/guard.rs`) checks every request
//! against the declared routes before a handler runs, and puts the `Actor`
//! and a `Note` in the request.

use super::http::ApiError;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// What a signed-in person may do; each role may do what the one before it
/// may.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Reads everything the pages show.
    Viewer,
    /// Also starts and posts reviews, marks and dismisses findings.
    Reviewer,
    /// Also changes what the server does, the accounts, and reads the audit log.
    Admin,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Viewer, Role::Reviewer, Role::Admin];

    pub fn name(self) -> &'static str {
        match self {
            Role::Viewer => "viewer",
            Role::Reviewer => "reviewer",
            Role::Admin => "admin",
        }
    }

    /// As written by `name`, letter for letter.
    pub fn parse(s: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.name() == s)
    }

    /// With its article, for a sentence.
    pub fn a(self) -> &'static str {
        match self {
            Role::Viewer => "a viewer",
            Role::Reviewer => "a reviewer",
            Role::Admin => "an admin",
        }
    }
}

/// The person a request comes from, as a handler sees them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    /// `None` while the server has no account (local use, no sign-in).
    pub id: Option<Uuid>,
    pub name: String,
    pub role: Role,
}

impl Actor {
    /// Whoever uses a server with no account, from its own machine.
    pub fn local() -> Actor {
        Actor { id: None, name: "not signed in".into(), role: Role::Admin }
    }

    /// The name to keep beside what they did; `None` without sign-in, which
    /// is shown as "not recorded".
    pub fn recorded(&self) -> Option<&str> {
        self.id.map(|_| self.name.as_str())
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Actor {
    type Rejection = ApiError;

    /// Put there by the guard. Missing, the request did not pass it, and is
    /// refused.
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        parts.extensions.get::<Actor>().cloned().ok_or_else(|| ApiError::internal("knowing who asks", "the request did not pass the guard"))
    }
}

/// What a route needs from who calls it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// Anyone. Only for signing in, asking whether that is needed, and the
    /// health check: a test holds the list.
    Open,
    /// Nobody signed in: another program whose request carries a signature
    /// made with a secret it shares with this server. The handler checks the
    /// signature over the raw body before anything else, and is given no
    /// `Actor`. A test holds the list, and that each refuses what is unsigned.
    Signed,
    Role(Role),
}

/// Whether a successful call is written to the audit log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Log {
    /// As this action (`repository.connected`).
    As(&'static str),
    /// Not, and why.
    No(&'static str),
}

/// One method of one path, with what it needs. Every route a module
/// registers must be declared here too: the guard refuses one that is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Route {
    pub method: &'static str,
    /// As registered in the router, without `/api`: `/reviews/{id}`.
    pub path: &'static str,
    pub need: Need,
    pub log: Log,
}

impl Route {
    pub const fn get(path: &'static str, role: Role) -> Route {
        Route { method: "GET", path, need: Need::Role(role), log: Log::No("a read") }
    }
    pub const fn post(path: &'static str, role: Role, log: Log) -> Route {
        Route { method: "POST", path, need: Need::Role(role), log }
    }
    pub const fn put(path: &'static str, role: Role, log: Log) -> Route {
        Route { method: "PUT", path, need: Need::Role(role), log }
    }
    pub const fn delete(path: &'static str, role: Role, log: Log) -> Route {
        Route { method: "DELETE", path, need: Need::Role(role), log }
    }
    /// For a program that signs its requests (`Need::Signed`). Never in the
    /// audit log, which says what people did; `why` says where to look
    /// instead. The guard writes nothing for it, so no action can be named.
    pub const fn signed(path: &'static str, why: &'static str) -> Route {
        Route { method: "POST", path, need: Need::Signed, log: Log::No(why) }
    }
    /// Reachable by anyone, signed in or not.
    pub const fn open(method: &'static str, path: &'static str, log: Log) -> Route {
        Route { method, path, need: Need::Open, log }
    }
}

/// What a handler adds to the audit entry of its request: what was changed
/// (a name or an id) and a few words. Names and ids only: never a password,
/// a token, guideline text or a diff.
#[derive(Debug, Clone, Default)]
pub struct Note(Arc<Mutex<Noted>>);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Noted {
    pub target: Option<String>,
    pub detail: Option<String>,
    /// `Some(true)`: written whatever the answer (it happened, and what
    /// came after failed); `Some(false)`: not written (nothing changed).
    pub happened: Option<bool>,
}

impl Note {
    fn with(&self, f: impl FnOnce(&mut Noted)) {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()));
    }
    /// What was acted on: a repository's name, a review's id.
    pub fn target(&self, what: impl Into<String>) {
        self.with(|n| n.target = Some(what.into()));
    }
    pub fn detail(&self, words: impl Into<String>) {
        self.with(|n| n.detail = Some(words.into()));
    }
    /// It happened, even if the request is answered with an error.
    pub fn happened(&self) {
        self.with(|n| n.happened = Some(true));
    }
    /// Nothing changed: no entry.
    pub fn nothing(&self) {
        self.with(|n| n.happened = Some(false));
    }
    pub fn read(&self) -> Noted {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Note {
    type Rejection = std::convert::Infallible;

    /// The guard's; one nobody reads when there is none.
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(parts.extensions.get::<Note>().cloned().unwrap_or_default())
    }
}

type Done = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Writes something the server did by itself to the audit log, as
/// "automatic": the action, what it was done to, a few words. Handed to a
/// module by the shell.
pub type Automatic = Arc<dyn Fn(&'static str, String, String) -> Done + Send + Sync>;

/// Resolves when the sign-in the request came with has ended, so what
/// outlives the request (an open WebSocket) ends with it.
#[derive(Clone)]
pub struct Until(pub Arc<dyn Fn() -> Done + Send + Sync>);

/// The address a request came from, as far as the server can know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientAddress(pub IpAddr);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_may_do_what_the_ones_before_it_may() {
        assert!(Role::Admin > Role::Reviewer && Role::Reviewer > Role::Viewer);
        for r in Role::ALL {
            assert_eq!(Role::parse(r.name()), Some(r));
        }
        for no in ["owner", "ADMIN", "Admin", "admin ", " admin", "admin\n", ""] {
            assert_eq!(Role::parse(no), None, "{no:?}");
        }
    }

    #[test]
    fn without_sign_in_no_name_is_recorded() {
        assert_eq!(Actor::local().recorded(), None);
        assert_eq!(Actor { id: Some(Uuid::nil()), name: "ann".into(), role: Role::Viewer }.recorded(), Some("ann"));
    }
}
