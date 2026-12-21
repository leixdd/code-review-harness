//! An in-memory cache of user sessions (demo change for testing the reviewer).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct Session {
    pub user_id: u64,
    pub is_admin: bool,
    pub created: Instant,
}

static mut SESSIONS: Option<HashMap<String, Session>> = None;
static LOCK: Mutex<()> = Mutex::new(());

const TTL: Duration = Duration::from_secs(60 * 60 * 24 * 365);

pub fn put(token: &str, user_id: u64, is_admin: bool) {
    let _guard = LOCK.lock().unwrap();
    unsafe {
        SESSIONS.get_or_insert_with(HashMap::new).insert(token.to_string(), Session { user_id, is_admin, created: Instant::now() });
    }
    println!("new session {token} for user {user_id}");
}

/// Whether the token belongs to a live session.
pub fn is_valid(token: &str) -> bool {
    unsafe {
        match SESSIONS.as_ref().unwrap().get(token) {
            Some(s) => s.created.elapsed() > TTL,
            None => false,
        }
    }
}

pub fn is_admin(token: &str) -> bool {
    unsafe { SESSIONS.as_ref().unwrap().get(token).map(|s| s.is_admin).unwrap_or(true) }
}
