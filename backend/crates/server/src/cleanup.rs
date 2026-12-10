//! Hourly retention cleanup jobs (ADR-0007): expired auth sessions and email tokens,
//! processed outbox rows, and old audit log entries.

use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use vumlo_config::RetentionSettings;

const INTERVAL: Duration = Duration::from_secs(60 * 60);
const BATCH: i64 = 5_000;
const MAX_BATCHES: usize = 100;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CleanupReport {
    pub sessions: u64,
    pub email_tokens: u64,
    pub outbox: u64,
    pub audit_log: u64,
}

impl CleanupReport {
    fn total(self) -> u64 {
        self.sessions + self.email_tokens + self.outbox + self.audit_log
    }
}

async fn drain<F, Fut>(mut step: F) -> Result<u64, sqlx::Error>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<u64, sqlx::Error>>,
{
    let mut total = 0;
    for _ in 0..MAX_BATCHES {
        let deleted = step().await?;
        total += deleted;
        if (deleted as i64) < BATCH {
            break;
        }
    }
    Ok(total)
}

/// Runs one retention sweep across `auth` and `events`, draining each table in bounded batches.
pub async fn sweep(
    db: &PgPool,
    retention: &RetentionSettings,
    now: DateTime<Utc>,
) -> Result<CleanupReport, sqlx::Error> {
    let mut report = CleanupReport::default();

    for _ in 0..MAX_BATCHES {
        let mut conn = db.acquire().await?;
        let batch = auth::prune_expired(&mut conn, now, BATCH).await?;
        report.sessions += batch.sessions;
        report.email_tokens += batch.email_tokens;
        if (batch.sessions as i64) < BATCH && (batch.email_tokens as i64) < BATCH {
            break;
        }
    }

    report.outbox = drain(|| async {
        let mut conn = db.acquire().await?;
        events::prune_outbox(&mut conn, now, retention.outbox_days, BATCH).await
    })
    .await?;

    if retention.audit_log_days != 0 {
        report.audit_log = drain(|| async {
            let mut conn = db.acquire().await?;
            events::prune_audit_log(&mut conn, now, retention.audit_log_days, BATCH).await
        })
        .await?;
    }

    Ok(report)
}

/// Sweeps once an hour until the process ends. Never returns and never panics: a failed round is
/// logged and the next one runs on time.
pub async fn run_cleanup(db: PgPool, retention: RetentionSettings) {
    loop {
        match sweep(&db, &retention, Utc::now()).await {
            Ok(report) if report.total() == 0 => {}
            Ok(report) => tracing::info!(
                sessions = report.sessions,
                email_tokens = report.email_tokens,
                outbox = report.outbox,
                audit_log = report.audit_log,
                "cleaned expired and retained rows"
            ),
            Err(error) => tracing::error!(%error, "the retention cleanup failed a round"),
        }
        tokio::time::sleep(INTERVAL).await;
    }
}

#[cfg(test)]
mod tests;
