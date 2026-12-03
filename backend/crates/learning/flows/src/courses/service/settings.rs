//! Cross-crate gradebook settings flow enforcing `progress` `pass_mark` coupling (ADR-0089,
//! ADR-0099).

use sqlx::{Connection as _, PgConnection};
use uuid::Uuid;

use crate::LearningError;
use access::Actor;
use events::{self, Event};
use gradebook::{self, Settings, SettingsPatch};
use vumlo_config::GradingScale;

/// Updates a course's gradebook settings (`target`, `pass_mark`, `layout`). Refuses `409 Conflict`
/// when clearing `pass_mark` while `progress::CompletionMode::AllTrackedAndPassMark` is active,
/// and emits `Event::CourseProgressRecheck` when settings change under that mode.
pub async fn update_gradebook_settings(
    conn: &mut PgConnection,
    actor: &Actor,
    scale: GradingScale,
    course_id: Uuid,
    patch: SettingsPatch,
) -> Result<Settings, LearningError> {
    // Savepoint so `gradebook::update_settings` authorizes and validates first (404/403/409/422)
    // without leaving uncommitted writes if the pass_mark coupling check refuses below.
    let mut sp = conn.begin().await?;
    let settings = gradebook::update_settings(&mut sp, actor, scale, course_id, patch).await?;
    progress::lock_settings(&mut sp, course_id).await?;
    let pass_mark_mode = progress::has_pass_mark_mode(&mut sp, course_id).await?;
    if settings.pass_mark.is_none() && pass_mark_mode {
        sp.rollback().await?;
        return Err(LearningError::PassMarkRequiredForCompletion);
    }
    if pass_mark_mode {
        events::emit(&mut sp, Event::CourseProgressRecheck { course_id }).await?;
    }
    sp.commit().await?;
    Ok(settings)
}
