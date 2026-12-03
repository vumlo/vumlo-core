//! Outbox handler for course-wide completion re-evaluation (ADR-0099).

use events::{HandlerError, Handlers, OutboxEvent};
use sqlx::PgPool;
use uuid::Uuid;
use vumlo_config::GradingScale;

const COURSE_PROGRESS_RECHECK: &str = "course.progress_recheck";
const ENROLLMENT_CHANGED: &str = "enrollment.changed";

/// Handles `course.progress_recheck` and `enrollment.changed` by re-evaluating the course's
/// item and course completion state in one transaction.
pub fn event_handlers(pool: PgPool, scale: GradingScale) -> Handlers {
    let for_recheck = pool.clone();
    let for_enrollment = pool;
    Handlers::default()
        .on(COURSE_PROGRESS_RECHECK, move |event| {
            let pool = for_recheck.clone();
            Box::pin(async move { recheck(&pool, scale, &event).await.map_err(HandlerError) })
        })
        .on(ENROLLMENT_CHANGED, move |event| {
            let pool = for_enrollment.clone();
            Box::pin(async move { recheck(&pool, scale, &event).await.map_err(HandlerError) })
        })
}

fn course_id(event: &OutboxEvent) -> Option<Uuid> {
    event.payload["course_id"].as_str()?.parse().ok()
}

async fn recheck(pool: &PgPool, scale: GradingScale, event: &OutboxEvent) -> Result<(), String> {
    let course_id = course_id(event).ok_or("the event names no course")?;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    progress::recheck_course(&mut tx, scale, course_id)
        .await
        .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())
}
