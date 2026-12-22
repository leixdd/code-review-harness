//! Slowing down password guessing. Failed sign-ins are counted, in the
//! database so a restart forgets nothing, for the name tried, for the
//! address they come from, and, for a browser the account has signed in
//! from before, for that browser alone.
//!
//! After some free tries a key has to wait, twice as long each time up to
//! 15 minutes; tries made while waiting are refused without being counted,
//! so nobody can stretch a wait by hammering. A stranger guessing at a name
//! can keep strangers waiting, but not its owner: an attempt from a browser
//! the account has signed in from is counted by itself, sessions and tokens
//! are not touched, and `reviewer-server account unlock` clears a name.

use super::secrets::sha256;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use std::net::IpAddr;
use uuid::Uuid;

/// What an attempt is counted under, and how many failures are free.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    text: String,
    free: i32,
}

/// The first wait, the longest, and how long after the last try a count is
/// forgotten, in seconds.
const FIRST: f64 = 30.0;
const LONGEST: f64 = 900.0;
const FORGOTTEN: f64 = 3600.0;

impl Key {
    /// Whether the name is an account's or not: the throttle tells nothing.
    pub fn name(name: &str) -> Key {
        Key { text: format!("name:{}", name.trim().to_lowercase()), free: 5 }
    }
    /// An IPv6 caller usually has a whole /64 to itself.
    pub fn address(a: IpAddr) -> Key {
        let text = match a.to_canonical() {
            IpAddr::V4(a) => format!("address:{a}"),
            IpAddr::V6(a) => format!("address:{:x?}", &a.segments()[..4]),
        };
        Key { text, free: 20 }
    }
    /// Per account: signing in to one's own from a shared browser must not
    /// buy more guesses at another's there.
    pub fn device(hash: &[u8], account: Uuid) -> Key {
        Key { text: format!("device:{account}:{hash:x?}"), free: 10 }
    }
    /// The current password, asked again of who is signed in.
    pub fn own_password(account: Uuid) -> Key {
        Key { text: format!("own:{account}"), free: 10 }
    }
    fn hash(&self) -> Vec<u8> {
        sha256(&self.text)
    }
}

/// An attempt counted, before its password is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    /// It may go on; failing, the next one waits until then (`None`: not).
    Go { then_wait_until: Option<DateTime<Utc>> },
    /// It may not, for this many seconds.
    Wait { secs: i64 },
}

pub fn secs_until(t: DateTime<Utc>) -> i64 {
    ((t - Utc::now()).num_milliseconds() as f64 / 1000.0).ceil().max(1.0) as i64
}

/// Counts an attempt as failed before the password is checked, in one
/// statement, so many at once cannot all slip under the limit. A right
/// password takes it back (`forgive`, `clear`).
pub async fn count(pool: &PgPool, key: &Key) -> sqlx::Result<Attempt> {
    let row: Option<(Option<DateTime<Utc>>,)> = sqlx::query_as(
        "INSERT INTO sign_in_throttle AS t (key, failures, last_at) VALUES ($1, 1, now())
         ON CONFLICT (key) DO UPDATE SET
             failures = CASE WHEN t.last_at < now() - make_interval(secs => $3) THEN 1 ELSE t.failures + 1 END,
             last_at = now(),
             blocked_until = CASE WHEN t.last_at < now() - make_interval(secs => $3) OR t.failures + 1 < $2 THEN NULL
                 ELSE now() + make_interval(secs => LEAST($5, $4 * power(2::float8, LEAST(t.failures + 1 - $2, 20)::float8))) END
         WHERE t.blocked_until IS NULL OR t.blocked_until <= now()
         RETURNING blocked_until",
    )
    .bind(key.hash())
    .bind(key.free)
    .bind(FORGOTTEN)
    .bind(FIRST)
    .bind(LONGEST)
    .fetch_optional(pool)
    .await?;
    if let Some((next,)) = row {
        return Ok(Attempt::Go { then_wait_until: next });
    }
    let until: Option<(Option<DateTime<Utc>>,)> = sqlx::query_as("SELECT blocked_until FROM sign_in_throttle WHERE key = $1").bind(key.hash()).fetch_optional(pool).await?;
    Ok(Attempt::Wait { secs: until.and_then(|u| u.0).map(secs_until).unwrap_or(1) })
}

/// Takes one counted attempt back: the password was right. For an address,
/// whose other failures stay counted: signing in to one's own account must
/// not buy more guesses at another's. Only the wait this attempt set
/// itself (`own`, from `count`) goes: one that a failure set meanwhile stays.
pub async fn forgive(pool: &PgPool, key: &Key, own: Option<DateTime<Utc>>) -> sqlx::Result<()> {
    sqlx::query("UPDATE sign_in_throttle SET failures = GREATEST(failures - 1, 0), blocked_until = NULLIF(blocked_until, $2) WHERE key = $1").bind(key.hash()).bind(own).execute(pool).await.map(|_| ())
}

/// Forgets a key's failures: the password was right. Not while another
/// attempt's failure keeps the key waiting: then only this one is taken back.
pub async fn clear(pool: &PgPool, key: &Key, own: Option<DateTime<Utc>>) -> sqlx::Result<()> {
    forgive(pool, key, own).await?;
    sqlx::query("DELETE FROM sign_in_throttle WHERE key = $1 AND (blocked_until IS NULL OR blocked_until <= now())").bind(key.hash()).execute(pool).await.map(|_| ())
}

/// Forgets a name's failures and its wait: a person on the machine says so.
pub async fn unlock(pool: &PgPool, name: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sign_in_throttle WHERE key = $1").bind(Key::name(name).hash()).execute(pool).await.map(|_| ())
}

pub async fn clear_name(tx: &mut Transaction<'_, Postgres>, name: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sign_in_throttle WHERE key = $1").bind(Key::name(name).hash()).execute(&mut **tx).await.map(|_| ())
}

/// Counts nobody needs any more.
pub async fn sweep(pool: &PgPool) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sign_in_throttle WHERE last_at < now() - make_interval(secs => $1)").bind(FORGOTTEN + LONGEST).execute(pool).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_the_name_whatever_its_case_and_an_ipv6_network() {
        assert_eq!(Key::name(" Ann "), Key::name("ann"));
        let a = |s: &str| Key::address(s.parse().unwrap());
        assert_eq!(a("2001:db8:1:2:aaaa::1"), a("2001:db8:1:2::9"));
        assert_ne!(a("2001:db8:1:2::1"), a("2001:db8:1:3::1"));
        assert_eq!(a("::ffff:192.0.2.7"), a("192.0.2.7"));
        assert_ne!(a("192.0.2.7"), a("192.0.2.8"));
    }

    /// What the next attempt waits, in seconds, if this one fails.
    async fn next_wait(pool: &PgPool, key: &Key) -> i64 {
        match count(pool, key).await.unwrap() {
            Attempt::Go { then_wait_until } => then_wait_until.map(secs_until).unwrap_or(0),
            Attempt::Wait { .. } => panic!("it has to wait"),
        }
    }

    /// Against a real database only (`REVIEWER_TEST_DATABASE_URL`).
    #[tokio::test]
    async fn a_success_takes_back_its_own_wait_and_no_other() {
        let Some(pool) = super::super::tests::pool().await else { return };
        for forgets in [false, true] {
            let key = Key::name(&format!("t-{}", Uuid::new_v4()));
            let back = async |own| if forgets { clear(&pool, &key, own).await.unwrap() } else { forgive(&pool, &key, own).await.unwrap() };
            for _ in 0..3 {
                next_wait(&pool, &key).await;
            }
            // Counted, and while its password is checked a guess fails.
            let Attempt::Go { then_wait_until: own } = count(&pool, &key).await.unwrap() else { panic!() };
            assert_eq!(own, None);
            assert_eq!(next_wait(&pool, &key).await, 30);
            back(own).await;
            assert!(matches!(count(&pool, &key).await.unwrap(), Attempt::Wait { .. }), "the guess's wait was wiped");
            // That wait over, a success that set one itself: it goes.
            sqlx::query("UPDATE sign_in_throttle SET blocked_until = now() - interval '1 second' WHERE key = $1").bind(key.hash()).execute(&pool).await.unwrap();
            let Attempt::Go { then_wait_until: own } = count(&pool, &key).await.unwrap() else { panic!() };
            assert!(own.is_some());
            back(own).await;
            assert_eq!(next_wait(&pool, &key).await, if forgets { 0 } else { 30 });
            sqlx::query("DELETE FROM sign_in_throttle WHERE key = $1").bind(key.hash()).execute(&pool).await.unwrap();
        }
    }

    /// Against a real database only (`REVIEWER_TEST_DATABASE_URL`).
    #[tokio::test]
    async fn waits_grow_are_not_stretched_by_hammering_and_many_at_once_do_not_slip_by() {
        let Some(pool) = super::super::tests::pool().await else { return };
        let key = Key::name(&format!("t-{}", Uuid::new_v4()));
        for _ in 0..4 {
            assert_eq!(next_wait(&pool, &key).await, 0);
        }
        assert_eq!(next_wait(&pool, &key).await, 30);
        // Refused, and not counted: the wait does not move.
        for _ in 0..20 {
            assert!(matches!(count(&pool, &key).await.unwrap(), Attempt::Wait { secs } if secs <= 30));
        }
        // The wait is over (moved back in the table, as time would): twice as long next.
        let pass = |pool: PgPool, h: Vec<u8>| async move { sqlx::query("UPDATE sign_in_throttle SET blocked_until = now() - interval '1 second' WHERE key = $1").bind(h).execute(&pool).await.unwrap() };
        for want in [60, 120, 240, 480, 900, 900] {
            pass(pool.clone(), key.hash()).await;
            assert_eq!(next_wait(&pool, &key).await, want);
        }
        pass(pool.clone(), key.hash()).await;
        clear(&pool, &key, None).await.unwrap();
        // Forty at once: only the free ones and the one that starts the wait.
        let mut tries = tokio::task::JoinSet::new();
        for _ in 0..40 {
            let (pool, key) = (pool.clone(), key.clone());
            tries.spawn(async move { count(&pool, &key).await.unwrap() });
        }
        let went = tries.join_all().await.into_iter().filter(|a| matches!(a, Attempt::Go { .. })).count();
        assert_eq!(went, 5);
        sqlx::query("DELETE FROM sign_in_throttle WHERE key = $1").bind(key.hash()).execute(&pool).await.unwrap();
    }
}
