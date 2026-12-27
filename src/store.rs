//! Opens the SQLite database and applies each module's schema.
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::Router;
use rusqlite::{Connection, OptionalExtension};

/// One self-contained feature.
pub struct Module {
    pub name: &'static str,
    /// Run once each, in order. Only ever append to this list.
    pub migrations: &'static [&'static str],
    /// What export and restore cover, parents before children.
    pub tables: &'static [&'static str],
    pub routes: fn() -> Router<Db>,
}

/// One connection: a single user needs no more, and it rules out lock errors.
#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

impl Db {
    /// Do not hold the guard across an `.await`.
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        // A panicked transaction has already rolled back when it was dropped.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Opens (creating if needed) the database at `path` and brings it up to date.
pub fn open(path: &Path, modules: &[Module]) -> Result<Db, String> {
    let fail = |e: rusqlite::Error| e.to_string();
    let mut conn = Connection::open(path).map_err(fail)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;
         CREATE TABLE IF NOT EXISTS migrations (
             module TEXT PRIMARY KEY, version INTEGER NOT NULL);",
    )
    .map_err(fail)?;
    for module in modules {
        migrate(&mut conn, module).map_err(|e| format!("migrate {}: {e}", module.name))?;
    }
    Ok(Db(Arc::new(Mutex::new(conn))))
}

fn migrate(conn: &mut Connection, module: &Module) -> Result<(), String> {
    let fail = |e: rusqlite::Error| e.to_string();
    let tx = conn.transaction().map_err(fail)?;
    let version: usize = tx
        .query_row(
            "SELECT version FROM migrations WHERE module = ?1",
            [module.name],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(fail)?
        .unwrap_or(0) as usize;
    let pending = module
        .migrations
        .get(version..)
        .ok_or("database is newer than this program")?;
    for statement in pending {
        tx.execute_batch(statement).map_err(fail)?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO migrations VALUES (?1, ?2)",
        (module.name, module.migrations.len() as i64),
    )
    .map_err(fail)?;
    tx.commit().map_err(fail)
}
