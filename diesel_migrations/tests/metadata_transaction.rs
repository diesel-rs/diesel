#![cfg(all(feature = "sqlite", not(miri)))]

use std::fs;

use diesel::dsl::sql;
use diesel::prelude::*;
use diesel::sql_types::BigInt;
use diesel_migrations::{FileBasedMigrations, MigrationHarness};

#[test]
fn failed_migration_rolls_back_when_transaction_setting_is_omitted()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let migrations_dir = tempfile::tempdir()?;
    let migration_dir = migrations_dir.path().join("2020-01-01-000000_create_items");
    fs::create_dir(&migration_dir)?;
    fs::write(
        migration_dir.join("metadata.toml"),
        "# Use migration defaults\n",
    )?;
    fs::write(
        migration_dir.join("up.sql"),
        "CREATE TABLE items (id INTEGER PRIMARY KEY);
         INSERT INTO missing_table VALUES (1);",
    )?;

    let mut conn = SqliteConnection::establish(":memory:")?;
    let migrations = FileBasedMigrations::from_path(migrations_dir.path())?;
    assert!(conn.run_pending_migrations(migrations).is_err());

    let tables: i64 = diesel::select(sql::<BigInt>(
        "(SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'items')",
    ))
    .get_result(&mut conn)?;
    assert_eq!(tables, 0);
    Ok(())
}
