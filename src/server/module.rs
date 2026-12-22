//! What a module says about itself, so the shell can switch it on or off
//! without knowing it: its id (the name in `REVIEWER_MODULES`), what it
//! works on, its place in the navigation, its page paths, what each of its
//! routes needs, its migrations and the bridges it has with another module. Each module offers one
//! `MODULE` of this shape from its `mod.rs`; the shell lists them
//! (`server::MODULES`). Plain data, below the modules.

use super::access::Route;
use crate::shared::types::Material;
use sqlx::migrate::Migrator;

/// One module, as the shell sees it.
#[derive(Debug)]
pub struct Module {
    /// The name in `REVIEWER_MODULES` / `--modules` and `GET /api/modules`.
    pub id: &'static str,
    /// What it works on: its row in the module map.
    pub material: Material,
    /// Its place in the navigation, lowest first.
    pub order: u16,
    /// Its name for people.
    pub name: &'static str,
    /// The web page's paths that get `index.html` (a reload or a shared
    /// link opens the same view), in axum's form: `/reviews`,
    /// `/reviews/{*rest}`.
    pub pages: &'static [&'static str],
    /// Every route its router has, with the role it needs and how the audit
    /// log calls it. The shell's guard refuses a route that is not here,
    /// and a test holds this list against the router.
    pub routes: &'static [Route],
    /// Its own tables: `src/modules/<module>/migrations/*.sql`, run when it
    /// is on. Versions in its own range (the code reviewer 1000-1999, the
    /// next module 2000-2999; a bridge in the upper half of its module's
    /// range), so they never collide in sqlx's one `_sqlx_migrations` table.
    pub migrations: &'static Migrator,
    /// What links its tables to another module's (a foreign key), run only
    /// when both are on: `src/modules/<module>/migrations/with_<other>/`.
    pub bridges: &'static [Bridge],
}

/// Migrations that run only when this module and `with` are both on.
#[derive(Debug)]
pub struct Bridge {
    pub with: &'static str,
    pub migrations: &'static Migrator,
}
