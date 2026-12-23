//! The module's rules with no database: names, passwords, roles, the
//! limits, and the JSON shapes.

use super::secrets::Password;
use crate::server::access::Role;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MIN_PASSWORD: usize = 12;
/// More than anyone types; a limit on what is hashed.
pub const MAX_PASSWORD: usize = 200;
/// A session ends this long after its last use (a weekend and a bit)...
pub const SESSION_IDLE_HOURS: i32 = 72;
/// ...and this long after sign-in, used or not.
pub const SESSION_DAYS: i64 = 30;
/// A browser is remembered this long after its last sign-in.
pub const DEVICE_DAYS: i32 = 180;
/// The most tokens one account has at a time.
pub const MAX_TOKENS: i64 = 50;
/// The largest body these routes take.
pub const MAX_BODY_BYTES: usize = 16 * 1024;

/// How to make the first admin, said wherever sign-in is missing.
pub const FIRST_ADMIN: &str = "Create the first admin on the server's machine: reviewer-server account add <name> --role admin (it asks for the password).";

/// The one sentence for a wrong name, a wrong password and a disabled
/// account.
pub const NOT_RIGHT: &str = "The name or the password is not right.";

pub const LAST_ADMIN: &str = "This is the last enabled admin: make another account an admin first, or nobody could manage this server.";

/// A name as it is stored: letters, digits and `. _ - @ +`, at most 64.
/// ASCII only, so two names that look the same are the same.
pub fn check_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    let ok = (1..=64).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-@+".contains(c));
    if !ok {
        return Err("A name is 1 to 64 letters, digits, or . _ - @ +, without spaces.".into());
    }
    if name.eq_ignore_ascii_case("automatic") {
        return Err("\"automatic\" is what the audit log calls the server itself: choose another name.".into());
    }
    Ok(name.to_string())
}

/// A new password: length only (NIST SP 800-63B: no composition rules),
/// and not the account's own name.
pub fn check_password(password: &Password, name: &str) -> Result<(), String> {
    let n = password.text().chars().count();
    if n < MIN_PASSWORD {
        return Err(format!("A password has at least {MIN_PASSWORD} characters."));
    }
    if n > MAX_PASSWORD {
        return Err(format!("A password has at most {MAX_PASSWORD} characters."));
    }
    if password.text().trim().eq_ignore_ascii_case(name) {
        return Err("The password must not be the account's name.".into());
    }
    let first = password.text().chars().next().unwrap_or(' ');
    if password.text().trim_start_matches(first).is_empty() {
        return Err("The password must not be one character repeated.".into());
    }
    Ok(())
}

pub fn check_role(role: &str) -> Result<Role, String> {
    Role::parse(role).ok_or_else(|| "The role must be viewer, reviewer or admin.".to_string())
}

pub fn check_token_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if (1..=80).contains(&name.chars().count()) && !name.chars().any(char::is_control) {
        Ok(name.to_string())
    } else {
        Err("Give the token a name of 1 to 80 characters, so you know later what uses it.".into())
    }
}

/// A token's end, from the days asked; none asked: it does not expire.
pub fn token_end(days: Option<i64>, now: DateTime<Utc>) -> Result<Option<DateTime<Utc>>, String> {
    match days {
        None => Ok(None),
        Some(d) if (1..=3650).contains(&d) => Ok(Some(now + Duration::days(d))),
        Some(_) => Err("expires_in_days is from 1 to 3650, or left out for a token that does not expire.".into()),
    }
}

/// Written in the log instead of a name that is no account's: people type
/// their password in the name field.
pub const NO_ACCOUNTS_NAME: &str = "a name that is no account's";

/// The least the audit log is kept, so nobody removes what they have just
/// done.
pub const MIN_KEEP_DAYS: i64 = 30;

/// The one action the retention never removes.
pub const RETENTION_CHANGED: &str = "audit.retention_changed";

/// `keep_days`: 30 to 3650, or null to keep everything.
pub fn check_keep_days(days: Option<i64>) -> Result<Option<i32>, String> {
    match days {
        None => Ok(None),
        Some(d) if (MIN_KEEP_DAYS..=3650).contains(&d) => Ok(Some(d as i32)),
        Some(_) => Err(format!("keep_days is from {MIN_KEEP_DAYS} to 3650, or null to keep everything.")),
    }
}

#[derive(Debug, Deserialize)]
pub struct SignIn {
    pub name: String,
    pub password: Password,
}

#[derive(Debug, Deserialize)]
pub struct NewAccount {
    pub name: String,
    pub role: String,
    pub password: Password,
}

/// The keys given change.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountChange {
    pub role: Option<String>,
    pub enabled: Option<bool>,
    pub password: Option<Password>,
}

#[derive(Debug, Deserialize)]
pub struct NewPassword {
    pub current: Password,
    pub new: Password,
}

#[derive(Debug, Deserialize)]
pub struct NewToken {
    pub name: String,
    #[serde(default)]
    pub expires_in_days: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retention {
    // No default: an empty body must not mean "keep everything".
    #[serde(deserialize_with = "Option::deserialize")]
    pub keep_days: Option<i64>,
}

/// An account as an admin sees it.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AccountJson {
    pub id: Uuid,
    pub name: String,
    pub role: String,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub password_changed_at: DateTime<Utc>,
    pub last_signed_in_at: Option<DateTime<Utc>>,
    /// Live ones only.
    pub sessions: i64,
    pub tokens: i64,
}

/// A token as its owner sees it: never the token.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct TokenJson {
    pub id: Uuid,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expired: bool,
}

/// One entry of the audit log.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AuditJson {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub actor_id: Option<Uuid>,
    /// `null`: not recorded (no sign-in then), or see `how`.
    pub actor: Option<String>,
    pub how: String,
    pub token: Option<String>,
    pub action: String,
    pub target: String,
    pub detail: String,
    pub address: Option<String>,
}

/// Every action the audit log knows, for the page's filter. A test holds it
/// against the routes' declarations.
pub const ACTIONS: &[&str] = &[
    "account.added",
    "account.changed",
    "account.password_changed",
    "account.removed",
    "account.unlocked",
    "audit.retention_changed",
    "budget.changed",
    "calibration.labelled",
    "calibration.lines_changed",
    "calibration.lines_reset",
    "calibration.run_imported",
    "calibration.run_started",
    "check.passed",
    "check.sent_again",
    "finding.mark_removed",
    "finding.marked",
    "finding.withdrawn",
    "guidelines.changed",
    "guidelines.removed",
    "learning.added",
    "learning.changed",
    "learning.removed",
    "notifications.changed",
    "notifications.repository_changed",
    "notifications.tested",
    "reply.dropped",
    "reply.edited",
    "reply.sent",
    "repository.changed",
    "repository.connected",
    "repository.removed",
    "review.posted",
    "review.started",
    "settings.changed",
    "sign_in.done",
    "sign_in.failed",
    "sign_out.done",
    "sign_out.everywhere",
    "token.made",
    "token.revoked",
    "withdrawal.confirmed",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_and_never_the_servers_own() {
        assert_eq!(check_name(" ann.b+x@example.com ").unwrap(), "ann.b+x@example.com");
        for bad in ["", "a b", "аnn", &"x".repeat(65), "a/b", "Automatic", "<b>"] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_password_has_twelve_characters_and_is_not_the_name() {
        let check = |p: &str| check_password(&Password::new(p), "annabelle.smith");
        assert!(check("elevenchars").unwrap_err().contains("at least 12"));
        assert!(check("twelve chars").is_ok());
        assert!(check("十二文字のとても長い合言葉").is_ok());
        assert!(check(&"xy".repeat(101)).unwrap_err().contains("at most 200"));
        assert!(check("Annabelle.Smith").unwrap_err().contains("name"));
        assert!(check("aaaaaaaaaaaaaaaa").is_err());
    }

    #[test]
    fn days_are_checked_and_an_empty_retention_is_refused() {
        let now = Utc::now();
        assert_eq!(token_end(None, now).unwrap(), None);
        assert_eq!(token_end(Some(30), now).unwrap(), Some(now + Duration::days(30)));
        assert!(token_end(Some(0), now).is_err() && token_end(Some(4000), now).is_err());
        assert_eq!(check_keep_days(Some(90)).unwrap(), Some(90));
        assert_eq!(check_keep_days(Some(30)).unwrap(), Some(30));
        assert!(check_keep_days(Some(29)).is_err() && check_keep_days(Some(3651)).is_err());
        assert!(serde_json::from_str::<Retention>("{}").is_err());
        assert_eq!(serde_json::from_str::<Retention>(r#"{"keep_days": null}"#).unwrap().keep_days, None);
    }
}
