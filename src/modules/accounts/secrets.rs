//! Passwords, session ids and tokens: hashing them, checking them, making
//! them. Nothing here logs, and a `Password` cannot be printed.

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::Argon2;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use tokio::sync::Semaphore;

/// A password as it arrived. `Debug` and a wrong JSON type never show it.
#[derive(Clone)]
pub struct Password(String);

impl Password {
    pub fn new(s: impl Into<String>) -> Password {
        Password(s.into())
    }
    pub fn text(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(…)")
    }
}

impl<'de> serde::Deserialize<'de> for Password {
    /// serde's own message for a wrong type repeats the value; this one
    /// does not.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match serde_json::Value::deserialize(d) {
            Ok(serde_json::Value::String(s)) => Ok(Password(s)),
            _ => Err(serde::de::Error::custom("a password is text")),
        }
    }
}

/// Hashes at once: each takes about 19 MiB and a core, so a flood of
/// sign-ins waits here instead of taking the server's memory.
static AT_ONCE: Semaphore = Semaphore::const_new(4);

/// What an unknown name's password is checked against, so the answer takes
/// as long as a known one's.
static NOBODY: LazyLock<String> = LazyLock::new(|| hash_now("a password nobody has").unwrap_or_default());

/// argon2id, version 19, m=19456 KiB, t=2, p=1 (the crate's defaults and
/// OWASP's recommendation), with a random salt, as a PHC string.
fn hash_now(password: &str) -> Result<String, String> {
    let hash: PasswordHash = Argon2::default().hash_password(password.as_bytes()).map_err(|e| e.to_string())?;
    Ok(hash.to_string())
}

fn verify_now(password: &str, stored: &str) -> bool {
    PasswordHash::new(stored).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

async fn off_the_runtime<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let _turn = AT_ONCE.acquire().await.map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(f).await.map_err(|e| e.to_string())
}

pub async fn hash(password: &Password) -> Result<String, String> {
    let p = password.clone();
    off_the_runtime(move || hash_now(p.text())).await?
}

/// Whether it is the password of `stored`. With no stored hash (an unknown
/// name) the same work is done and the answer is no.
pub async fn verify(password: &Password, stored: Option<String>) -> Result<bool, String> {
    let p = password.clone();
    off_the_runtime(move || {
        let right = verify_now(p.text(), stored.as_deref().unwrap_or(&NOBODY));
        right && stored.is_some()
    })
    .await
}

/// 32 random bytes from the operating system, as 64 hex digits.
pub fn random() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// What is stored of a session id or a token. SHA-256 is enough for 256
/// random bits (a password gets argon2id).
pub fn sha256(s: &str) -> Vec<u8> {
    Sha256::digest(s.as_bytes()).to_vec()
}

/// The start of every API token, so one left in a file is recognised.
pub const TOKEN_PREFIX: &str = "rvw_";

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_password_is_hashed_with_argon2id_and_a_salt_and_checked() {
        let p = Password::new("correct horse battery");
        let (a, b) = (hash(&p).await.unwrap(), hash(&p).await.unwrap());
        assert!(a.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{a}");
        assert_ne!(a, b);
        assert!(verify(&p, Some(a.clone())).await.unwrap());
        assert!(!verify(&Password::new("correct horse batterY"), Some(a)).await.unwrap());
        // An unknown name, even with the stand-in's own password.
        assert!(!verify(&Password::new("a password nobody has"), None).await.unwrap());
        assert!(!verify(&p, Some("not a hash".into())).await.unwrap());
    }

    /// The same work for an unknown name: the stand-in hash has the
    /// parameters new ones get.
    #[test]
    fn an_unknown_name_costs_the_same_work() {
        let of = |h: &str| h.split('$').take(4).map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(of(&NOBODY), of(&hash_now("x").unwrap()));
    }

    #[test]
    fn a_password_is_never_printed_nor_repeated_in_an_error() {
        assert_eq!(format!("{:?}", Password::new("hunter2hunter2")), "Password(…)");
        let e = serde_json::from_str::<Password>("123456789012").unwrap_err().to_string();
        assert!(!e.contains("123456789012") && e.contains("a password is text"), "{e}");
    }

    #[test]
    fn random_values_differ_and_are_stored_as_a_hash() {
        let (a, b) = (random().unwrap(), random().unwrap());
        assert!(a.len() == 64 && a != b);
        assert_eq!(sha256("abc")[..4], [0xba, 0x78, 0x16, 0xbf]);
    }
}
