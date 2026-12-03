//! Gradebook settings route coordinated with `progress` completion mode (ADR-0089, ADR-0099).

use api_types::{GradebookSettings, ProblemDetails};
use axum::Json;
use axum::extract::{Path, State};
use uuid::Uuid;

use crate::courses::service;
use crate::{LearningError, LearningState};
use access::Actor;
use common::{ApiError, ValidJson};
use gradebook::{api_settings, settings_patch};

/// Replaces the target, the pass mark and the layout of a course. Staff and admins; not in an
/// archived course; `409` on the twelve-point scale or when clearing `pass_mark` while
/// `all_tracked_and_pass_mark` is active.
///
/// The layout can be switched back and forth: nothing of the other layout is deleted.
#[utoipa::path(
    put,
    path = "/courses/{id}/gradebook/settings",
    tag = "gradebook",
    security(("cookie" = []), ("bearer" = [])),
    params(("id" = Uuid, Path, description = "Course id")),
    request_body = GradebookSettings,
    responses(
        (status = 200, description = "The settings", body = GradebookSettings),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "The caller may see the course but not change it",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 404, description = "No such course, or not visible to the caller",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 409, description = "The twelve-point scale has no course total, the course is archived, or `pass_mark` is required by course completion",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 422, description = "Invalid `target` or `pass_mark`", body = ProblemDetails,
            content_type = "application/problem+json"),
    )
)]
pub async fn put_settings(
    State(state): State<LearningState>,
    actor: Actor,
    Path(course_id): Path<Uuid>,
    ValidJson(request): ValidJson<GradebookSettings>,
) -> Result<Json<GradebookSettings>, ApiError> {
    let scale = state.config.institution.grading_scale;
    let patch = settings_patch(request);
    let mut tx = state.db.begin().await.map_err(LearningError::from)?;
    let settings =
        service::update_gradebook_settings(&mut tx, &actor, scale, course_id, patch).await?;
    tx.commit().await.map_err(LearningError::from)?;
    Ok(Json(api_settings(&settings)))
}
