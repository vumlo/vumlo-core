use chrono::{TimeDelta, Utc};
use server::cleanup::{CleanupReport, sweep};
use test_support::db_test;
use uuid::Uuid;
use vumlo_config::RetentionSettings;

#[tokio::test]
async fn sweep_cleans_expired_and_retained_rows_while_preserving_active_and_dead_rows() {
    db_test(async |pool| {
        let now = Utc::now();
        let user_id = test_support::insert_user(&pool, "u@x.edu", "student").await;

        // Sessions: 1 expired, 1 active.
        let expired_session = Uuid::now_v7();
        let active_session = Uuid::now_v7();
        sqlx::query!(
            "INSERT INTO auth.sessions (id, user_id, token_hash, kind, audience, expires_at)
             VALUES ($1, $2, $3, 'web', 'app', $4),
                    ($5, $2, $6, 'web', 'app', $7)",
            expired_session,
            user_id,
            &[1u8; 32][..],
            now - TimeDelta::minutes(1),
            active_session,
            &[2u8; 32][..],
            now + TimeDelta::hours(1),
        )
        .execute(&pool)
        .await
        .unwrap();

        // Email tokens: 1 expired, 1 used, 1 active unused.
        let expired_tok = Uuid::now_v7();
        let used_tok = Uuid::now_v7();
        let active_tok = Uuid::now_v7();
        sqlx::query!(
            "INSERT INTO auth.email_tokens (id, user_id, purpose, token_hash, created_at, expires_at, used_at)
             VALUES ($1, $2, 'verify', $3, $4, $5, NULL),
                    ($6, $2, 'reset',  $7, $4, $8, $5),
                    ($9, $2, 'verify', $10, $4, $8, NULL)",
            expired_tok,
            user_id,
            &[3u8; 32][..],
            now - TimeDelta::hours(2),
            now - TimeDelta::minutes(1),
            used_tok,
            &[4u8; 32][..],
            now + TimeDelta::hours(1),
            active_tok,
            &[5u8; 32][..],
        )
        .execute(&pool)
        .await
        .unwrap();

        // Outbox: 1 old processed, 1 recent processed, 1 pending, 1 dead letter.
        let old_outbox = Uuid::now_v7();
        let recent_outbox = Uuid::now_v7();
        let pending_outbox = Uuid::now_v7();
        let dead_outbox = Uuid::now_v7();
        sqlx::query!(
            "INSERT INTO events.outbox (id, type, version, payload, occurred_at, processed_at, failed_at, last_error)
             VALUES ($1, 'grade.published', 1, '{}', $2, $2, NULL, NULL),
                    ($3, 'grade.published', 1, '{}', $4, $4, NULL, NULL),
                    ($5, 'grade.published', 1, '{}', $2, NULL, NULL, NULL),
                    ($6, 'grade.published', 1, '{}', $2, NULL, $2, 'dead')",
            old_outbox,
            now - TimeDelta::days(15),
            recent_outbox,
            now - TimeDelta::days(5),
            pending_outbox,
            dead_outbox,
        )
        .execute(&pool)
        .await
        .unwrap();

        // Audit log: 1 old, 1 recent.
        let old_audit = Uuid::now_v7();
        let recent_audit = Uuid::now_v7();
        sqlx::query!(
            "INSERT INTO events.audit_log (id, actor_id, source, action, resource_type, resource_id, at, meta)
             VALUES ($1, NULL, 'cli', 'test.old', 'course', $2, $3, '{}'),
                    ($4, NULL, 'cli', 'test.recent', 'course', $2, $5, '{}')",
            old_audit,
            Uuid::now_v7(),
            now - TimeDelta::days(400),
            recent_audit,
            now - TimeDelta::days(10),
        )
        .execute(&pool)
        .await
        .unwrap();

        // First run with audit_log_days = 0 keeps both audit entries while cleaning the rest.
        let keep_audit = RetentionSettings {
            outbox_days: 14,
            audit_log_days: 0,
        };
        assert_eq!(
            sweep(&pool, &keep_audit, now).await.unwrap(),
            CleanupReport {
                sessions: 1,
                email_tokens: 2,
                outbox: 1,
                audit_log: 0,
            }
        );

        // Second run with audit_log_days = 365 removes the 400-day-old audit row only.
        let default_retention = RetentionSettings::default();
        assert_eq!(
            sweep(&pool, &default_retention, now).await.unwrap(),
            CleanupReport {
                sessions: 0,
                email_tokens: 0,
                outbox: 0,
                audit_log: 1,
            }
        );

        assert_eq!(
            sqlx::query_scalar!("SELECT id FROM auth.sessions")
                .fetch_all(&pool)
                .await
                .unwrap(),
            vec![active_session]
        );
        assert_eq!(
            sqlx::query_scalar!("SELECT id FROM auth.email_tokens")
                .fetch_all(&pool)
                .await
                .unwrap(),
            vec![active_tok]
        );
        let mut outbox = sqlx::query_scalar!("SELECT id FROM events.outbox")
            .fetch_all(&pool)
            .await
            .unwrap();
        let mut expected_outbox = vec![recent_outbox, pending_outbox, dead_outbox];
        outbox.sort();
        expected_outbox.sort();
        assert_eq!(outbox, expected_outbox);
        assert_eq!(
            sqlx::query_scalar!("SELECT id FROM events.audit_log")
                .fetch_all(&pool)
                .await
                .unwrap(),
            vec![recent_audit]
        );
    })
    .await;
}
