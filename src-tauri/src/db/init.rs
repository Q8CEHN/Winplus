use anyhow::Context;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::ConnectOptions;
use sqlx::SqlitePool;
use tauri::AppHandle;

use crate::core::Result;
use crate::db::db_path;

pub async fn init(app: &AppHandle) -> Result<SqlitePool> {
    let path = db_path(app)?;

    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .disable_statement_logging();

    let pool = SqlitePoolOptions::new()
        .connect_with(options)
        .await
        .with_context(|| format!("failed to open sqlite database at {path:?}"))?;

    let migrator = sqlx::migrate!("./migrations");
    reconcile_line_ending_checksums(&pool, &migrator).await;
    migrator
        .run(&pool)
        .await
        .context("failed to run sqlite migrations")?;

    log::info!("sqlite pool ready at {path:?}");
    Ok(pool)
}

/// 迁移文件在 Windows 上被检出成 CRLF 时，内嵌 SQL 的校验和会变，
/// 已经跑过的迁移就会报 "previously applied but has been modified"。
/// 这里只在「记录的校验和 == 换行符互换后的校验和」时把它改成当前值，
/// 真正被改过内容的迁移仍然会报错。
async fn reconcile_line_ending_checksums(pool: &SqlitePool, migrator: &sqlx::migrate::Migrator) {
    use sha2::{Digest, Sha384};

    let table_exists: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_optional(pool)
    .await
    .unwrap_or(None);
    if table_exists.is_none() {
        return;
    }

    for migration in migrator.iter() {
        if migration.migration_type.is_down_migration() {
            continue;
        }
        let sql = migration.sql.as_str();
        let swapped = if sql.contains("\r\n") {
            sql.replace("\r\n", "\n")
        } else {
            sql.replace('\n', "\r\n")
        };
        let swapped_checksum = Sha384::digest(swapped.as_bytes()).to_vec();
        let current: &[u8] = &migration.checksum;
        if swapped_checksum.as_slice() == current {
            continue;
        }

        match sqlx::query(
            "UPDATE _sqlx_migrations SET checksum = ? WHERE version = ? AND checksum = ?",
        )
        .bind(current)
        .bind(migration.version)
        .bind(swapped_checksum.as_slice())
        .execute(pool)
        .await
        {
            Ok(done) if done.rows_affected() > 0 => log::warn!(
                "migration {} checksum differed only by line endings; updated",
                migration.version
            ),
            Ok(_) => {}
            Err(err) => log::warn!("migration checksum reconcile failed: {err}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha384};

    #[tokio::test]
    async fn crlf_checksum_is_reconciled() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        let migrator = sqlx::migrate!("./migrations");
        migrator.run(&pool).await.unwrap();

        // 模拟：数据库是用另一种换行符的版本建的
        let m = migrator.iter().next().unwrap();
        let other = m.sql.as_str().replace('\n', "\r\n");
        let other_sum = Sha384::digest(other.as_bytes()).to_vec();
        sqlx::query("UPDATE _sqlx_migrations SET checksum = ? WHERE version = ?")
            .bind(other_sum.as_slice())
            .bind(m.version)
            .execute(&pool)
            .await
            .unwrap();
        assert!(migrator.run(&pool).await.is_err());

        reconcile_line_ending_checksums(&pool, &migrator).await;
        migrator.run(&pool).await.unwrap();

        // 真正改过内容的不放过
        sqlx::query("UPDATE _sqlx_migrations SET checksum = X'00' WHERE version = ?")
            .bind(m.version)
            .execute(&pool)
            .await
            .unwrap();
        reconcile_line_ending_checksums(&pool, &migrator).await;
        assert!(migrator.run(&pool).await.is_err());
    }
}
