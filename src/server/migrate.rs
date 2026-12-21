//! Running the migrations of the modules that are on. Each module keeps its
//! own in `src/modules/<module>/migrations/` (its tables) and, for a link to
//! another module's table, a bridge in `migrations/with_<other>/`, run only
//! when both are on. All share sqlx's one `_sqlx_migrations` table: each
//! module has its own range of versions, so they never collide, and a
//! version applied by a module that is now off is not an error. Switching a
//! module off never drops its tables; switching it on later runs its
//! migrations and bridges then.

use super::module::Module;
use anyhow::{Context, Result};
use sqlx::migrate::Migrator;
use sqlx::PgPool;

/// One set of migrations to run: a module's own, or a bridge.
pub struct Step {
    pub name: String,
    pub migrations: &'static Migrator,
}

/// What runs for these modules, in order: each module's own migrations (by
/// their versions), then the bridges whose two modules are both on.
pub fn plan(on: &[&'static Module]) -> Vec<Step> {
    let mut on: Vec<&'static Module> = on.to_vec();
    on.sort_by_key(|m| m.migrations.iter().map(|x| x.version).min().unwrap_or(i64::MAX));
    let is_on = |id: &str| on.iter().any(|m| m.id == id);
    let mut steps: Vec<Step> = on.iter().map(|m| Step { name: m.id.to_string(), migrations: m.migrations }).collect();
    for m in &on {
        for b in m.bridges.iter().filter(|b| is_on(b.with)) {
            steps.push(Step { name: format!("{} with {}", m.id, b.with), migrations: b.migrations });
        }
    }
    steps
}

/// Runs the plan. Safe at every start: what has run is not run again.
pub async fn run(pool: &PgPool, on: &[&'static Module]) -> Result<()> {
    for step in plan(on) {
        let mut migrator = Migrator::with_migrations(step.migrations.iter().cloned().collect());
        migrator.set_ignore_missing(true);
        migrator.run(pool).await.with_context(|| format!("running the migrations of {}", step.name))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// No two migrations anywhere share a version, and each module stays in
    /// a thousand of its own (the code reviewer 1000-1999, insights
    /// 2000-2999, each later module the thousand it chose: costs 3000-3999,
    /// guidelines 4000-4999), whatever its place in the navigation.
    #[test]
    fn versions_never_collide_and_stay_in_their_module_range() {
        let mut all = Vec::new();
        let mut thousands = Vec::new();
        for m in crate::server::MODULES.iter() {
            let own: Vec<i64> = m.migrations.iter().map(|x| x.version).collect();
            let bridges: Vec<i64> = m.bridges.iter().flat_map(|b| b.migrations.iter().map(|x| x.version)).collect();
            // Every bridge names a module the server knows, whatever else the module has.
            assert!(m.bridges.iter().all(|b| crate::server::MODULES.iter().any(|o| o.id == b.with)), "{}", m.id);
            // A bridge sits in its module's own thousand, so a module with bridges has migrations of its own.
            assert!(bridges.is_empty() || !own.is_empty(), "{} has bridges but no migrations of its own", m.id);
            let Some(first) = own.iter().min() else { continue };
            let thousand = first / 1000;
            assert!(thousand >= 1 && !thousands.contains(&thousand), "{} shares the thousand {thousand}", m.id);
            thousands.push(thousand);
            let range = thousand * 1000..(thousand + 1) * 1000;
            for version in own.iter().chain(&bridges).copied() {
                assert!(range.contains(&version), "{} {version}", m.id);
                all.push(version);
            }
        }
        assert_eq!(&thousands[..2], [1, 2], "the code reviewer's and insights' ranges never move");
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n);
    }
}
