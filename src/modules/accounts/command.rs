//! The commands on the server's machine (`reviewer-server account ...`):
//! the only way to make the first admin, and the way back in for one who
//! forgot a password. Whoever can run them has the database's address
//! already. A password is read from a prompt, or from standard input when
//! that is not a terminal, never from an argument (other programs can read
//! those).

use super::model::{self, FIRST_ADMIN};
use super::secrets::{self, Password};
use super::{db, throttle, NewEntry};
use crate::server::access::Role;
use anyhow::{anyhow, bail, Context, Result};
use sqlx::PgPool;
use std::io::{BufRead, IsTerminal};
use uuid::Uuid;

#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Adds an account; the first one must be an admin. Asks for the password.
    Add {
        name: String,
        /// viewer, reviewer or admin.
        #[arg(long)]
        role: String,
    },
    /// Gives an account a new password and ends its sessions and tokens.
    Password { name: String },
    /// Forgets the failed sign-ins counted for a name, so it can sign in at once.
    Unlock { name: String },
    /// Lists the accounts.
    List,
}

/// A password from the terminal, typed twice and not shown, or the first
/// line of standard input.
fn ask(what: &str) -> Result<Password> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        let first = rpassword::prompt_password(format!("{what}: ")).context("reading the password")?;
        let second = rpassword::prompt_password("Again: ").context("reading the password")?;
        if first != second {
            bail!("The two passwords are not the same.");
        }
        return Ok(Password::new(first));
    }
    let mut line = String::new();
    stdin.lock().read_line(&mut line).context("reading the password from standard input")?;
    Ok(Password::new(line.trim_end_matches(['\r', '\n'])))
}

/// The module's tables must be there: the shell runs its migrations first.
pub async fn run(pool: &PgPool, command: Command) -> Result<()> {
    match command {
        Command::Add { name, role } => {
            let (name, role) = (model::check_name(&name).map_err(|e| anyhow!(e))?, model::check_role(&role).map_err(|e| anyhow!(e))?);
            let first = check_first(db::any(pool).await?, role)?;
            add(pool, &name, role, &ask(&format!("Password for {name}"))?).await?;
            println!("Added {name}, {}.{}", role.a(), if first { " From now on everyone signs in, also on a server that is running." } else { "" });
        }
        Command::Password { name } => {
            let account = db::by_name(pool, name.trim()).await?.ok_or_else(|| anyhow!("There is no account called {name}."))?;
            let password = ask(&format!("New password for {}", account.name))?;
            set_password(pool, &account, &password).await?;
            println!("{} has a new password; its sessions and tokens have ended.{}", account.name, if account.enabled { "" } else { " The account is still disabled." });
        }
        Command::Unlock { name } => {
            unlock(pool, &name).await?;
            println!("Failed sign-ins as {} are forgotten.", name.trim());
        }
        Command::List => {
            let accounts = db::list(pool, None).await?;
            if accounts.is_empty() {
                println!("No account yet. {FIRST_ADMIN}");
            }
            for a in accounts {
                println!("{}\t{}\t{}", a.name, a.role, if a.enabled { "enabled" } else { "disabled" });
            }
        }
    }
    Ok(())
}

/// Whether this is the first account, which only an admin may be: nobody
/// could manage the server otherwise.
fn check_first(any: bool, role: Role) -> Result<bool> {
    if !any && role != Role::Admin {
        bail!("The first account must be an admin: use --role admin.");
    }
    Ok(!any)
}

async fn add(pool: &PgPool, name: &str, role: Role, password: &Password) -> Result<()> {
    model::check_password(password, name).map_err(|e| anyhow!(e))?;
    let hash = secrets::hash(password).await.map_err(|e| anyhow!(e))?;
    let mut tx = pool.begin().await?;
    db::take_turn(&mut tx).await?;
    check_first(db::any_now(&mut tx).await?, role)?;
    if !db::insert(&mut tx, Uuid::new_v4(), name, role, &hash).await? {
        bail!("There is already an account called {name}.");
    }
    tx.commit().await?;
    super::write(pool, entry("account.added", name, role.name())).await;
    Ok(())
}

async fn set_password(pool: &PgPool, account: &db::Account, password: &Password) -> Result<()> {
    model::check_password(password, &account.name).map_err(|e| anyhow!(e))?;
    let hash = secrets::hash(password).await.map_err(|e| anyhow!(e))?;
    let mut tx = pool.begin().await?;
    db::set_password(&mut tx, account.id, &hash).await?;
    throttle::clear_name(&mut tx, &account.name).await?;
    tx.commit().await?;
    super::write(pool, entry("account.changed", &account.name, "new password, its sessions and tokens ended")).await;
    Ok(())
}

async fn unlock(pool: &PgPool, name: &str) -> Result<()> {
    // Only an account's name is written, as for a failed sign-in.
    let account = db::by_name(pool, name.trim()).await?;
    throttle::unlock(pool, name).await?;
    let target = account.map(|a| a.name).unwrap_or_else(|| model::NO_ACCOUNTS_NAME.into());
    super::write(pool, entry("account.unlocked", &target, "its failed sign-ins are forgotten")).await;
    Ok(())
}

fn entry(action: &str, target: &str, detail: &str) -> NewEntry {
    NewEntry { how: "command", action: action.into(), target: target.into(), detail: detail.into(), ..NewEntry::default() }
}

/// For the other tests: an account made as the command makes one.
#[cfg(test)]
pub async fn add_for_tests(pool: &PgPool, name: &str, role: Role, password: &str) {
    add(pool, name, role, &Password::new(password)).await.unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against a real database only (`REVIEWER_TEST_DATABASE_URL`).
    #[tokio::test]
    async fn each_command_that_changes_something_is_in_the_audit_log() {
        let Some(pool) = super::super::pool_in("accounts_command").await else { return };
        sqlx::query("TRUNCATE accounts, account_sessions, account_tokens, account_devices, sign_in_throttle, audit_log").execute(&pool).await.unwrap();
        add(&pool, "ada", Role::Admin, &Password::new("made up for tests")).await.unwrap();
        let ada = db::by_name(&pool, "ada").await.unwrap().unwrap();
        set_password(&pool, &ada, &Password::new("another made up one")).await.unwrap();
        for name in ["ADA ", "my password by mistake"] {
            run(&pool, Command::Unlock { name: name.into() }).await.unwrap();
        }
        let log: Vec<(String, Option<String>, String, String, String)> = sqlx::query_as("SELECT how, actor_name, action, target, detail FROM audit_log ORDER BY id").fetch_all(&pool).await.unwrap();
        let entry = |action: &str, target: &str, detail: &str| ("command".to_string(), None, action.to_string(), target.to_string(), detail.to_string());
        assert_eq!(
            log,
            [
                entry("account.added", "ada", "admin"),
                entry("account.changed", "ada", "new password, its sessions and tokens ended"),
                entry("account.unlocked", "ada", "its failed sign-ins are forgotten"),
                entry("account.unlocked", "a name that is no account's", "its failed sign-ins are forgotten"),
            ]
        );
    }

    #[test]
    fn the_first_account_is_an_admin() {
        assert!(check_first(false, Role::Admin).unwrap());
        assert!(!check_first(true, Role::Viewer).unwrap());
        assert!(check_first(false, Role::Reviewer).unwrap_err().to_string().contains("must be an admin"));
    }
}
