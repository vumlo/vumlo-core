//! HTTP edge of `progress`: extractors, DTO mapping, OpenAPI annotations.

use access::{Actor, ActorSource};
use api_types::{
    CompletionMode as ApiCompletionMode, CompletionPolicyDto, CompletionPolicyKind,
    CompletionSettingsDto, CourseProgressMatrix, CourseProgressQuery, MyProgress, ProblemDetails,
    ProgressCell, ProgressFilterStatus as ApiProgressFilterStatus, ProgressItemColumn,
    ProgressStudentRow, UpdateCompletionSettingsRequest,
};
use axum::Json;
use axum::extract::{FromRef, Path, State};
use sqlx::types::Decimal;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use activity::CompletionPolicy;
use common::{ApiError, ValidJson, ValidQuery};

use super::ProgressState;
use super::model::{self, CompletionMode, ProgressFilterStatus};
use super::service::{self, ProgressError};

pub fn router<S>() -> OpenApiRouter<S>
where
    S: ActorSource + Clone + 'static,
    ProgressState: FromRef<S>,
{
    OpenApiRouter::new()
        .routes(routes!(get_completion_settings, put_completion_settings))
        .routes(routes!(get_my_progress))
        .routes(routes!(get_course_progress))
}

impl From<ProgressError> for ApiError {
    fn from(error: ProgressError) -> Self {
        match error {
            ProgressError::Forbidden(policy) => policy.into(),
            ProgressError::CourseNotFound => Self::NotFound,
            ProgressError::InvalidMode { field, message } => Self::invalid_field(field, message),
            ProgressError::Teaching(e) => e.into(),
            ProgressError::Content(e) => e.into(),
            ProgressError::Gradebook(e) => e.into(),
            ProgressError::Events(e) => e.into(),
            ProgressError::Db(e) => Self::from_db("progress", &e),
        }
    }
}

fn points(value: Decimal) -> String {
    format!("{value:.2}")
}

fn api_mode(mode: CompletionMode) -> ApiCompletionMode {
    match mode {
        CompletionMode::AllTracked => ApiCompletionMode::AllTracked,
        CompletionMode::AllTrackedAndPassMark => ApiCompletionMode::AllTrackedAndPassMark,
        CompletionMode::Off => ApiCompletionMode::Off,
    }
}

fn domain_mode(mode: ApiCompletionMode) -> CompletionMode {
    match mode {
        ApiCompletionMode::AllTracked => CompletionMode::AllTracked,
        ApiCompletionMode::AllTrackedAndPassMark => CompletionMode::AllTrackedAndPassMark,
        ApiCompletionMode::Off => CompletionMode::Off,
    }
}

fn domain_filter_status(status: ApiProgressFilterStatus) -> ProgressFilterStatus {
    match status {
        ApiProgressFilterStatus::All => ProgressFilterStatus::All,
        ApiProgressFilterStatus::Completed => ProgressFilterStatus::Completed,
        ApiProgressFilterStatus::InProgress => ProgressFilterStatus::InProgress,
        ApiProgressFilterStatus::NotStarted => ProgressFilterStatus::NotStarted,
    }
}

fn api_completion_policy(policy: CompletionPolicy) -> CompletionPolicyDto {
    match policy {
        CompletionPolicy::None => CompletionPolicyDto {
            kind: CompletionPolicyKind::None,
            points: None,
        },
        CompletionPolicy::Marked => CompletionPolicyDto {
            kind: CompletionPolicyKind::Marked,
            points: None,
        },
        CompletionPolicy::SubmittedOrGraded => CompletionPolicyDto {
            kind: CompletionPolicyKind::Submitted,
            points: None,
        },
        CompletionPolicy::Graded => CompletionPolicyDto {
            kind: CompletionPolicyKind::Graded,
            points: None,
        },
        CompletionPolicy::ScoreAtLeast(min) => CompletionPolicyDto {
            kind: CompletionPolicyKind::ScoreAtLeast,
            points: Some(points(min)),
        },
    }
}

/// Reads the course completion mode. Anyone who may view the course.
#[utoipa::path(
    get,
    path = "/courses/{id}/completion-settings",
    tag = "progress",
    security(("cookie" = []), ("bearer" = [])),
    params(("id" = Uuid, Path, description = "Course id")),
    responses(
        (status = 200, description = "Course completion settings", body = CompletionSettingsDto),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "Not allowed", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 404, description = "No such course, or not visible to the caller",
            body = ProblemDetails, content_type = "application/problem+json"),
    )
)]
async fn get_completion_settings(
    State(state): State<ProgressState>,
    actor: Actor,
    Path(course_id): Path<Uuid>,
) -> Result<Json<CompletionSettingsDto>, ApiError> {
    let mut conn = state.db.acquire().await.map_err(ProgressError::from)?;
    let mode = service::get_completion_settings(&mut conn, &actor, course_id).await?;
    Ok(Json(CompletionSettingsDto {
        mode: api_mode(mode),
    }))
}

/// Replaces the course completion mode. Staff, admins, and unit grants with `edit_content` or
/// `manage_courses`; not in an archived course.
#[utoipa::path(
    put,
    path = "/courses/{id}/completion-settings",
    tag = "progress",
    security(("cookie" = []), ("bearer" = [])),
    params(("id" = Uuid, Path, description = "Course id")),
    request_body = UpdateCompletionSettingsRequest,
    responses(
        (status = 200, description = "Updated course completion settings",
            body = CompletionSettingsDto),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "The caller may see the course but not change completion settings",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 404, description = "No such course, or not visible to the caller",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 409, description = "The course is archived",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 422, description = "Invalid completion mode for the institution scale or pass mark",
            body = ProblemDetails, content_type = "application/problem+json"),
    )
)]
async fn put_completion_settings(
    State(state): State<ProgressState>,
    actor: Actor,
    Path(course_id): Path<Uuid>,
    ValidJson(request): ValidJson<UpdateCompletionSettingsRequest>,
) -> Result<Json<CompletionSettingsDto>, ApiError> {
    let mut tx = state.db.begin().await.map_err(ProgressError::from)?;
    let mode = service::update_completion_settings(
        &mut tx,
        &actor,
        state.grading_scale,
        course_id,
        domain_mode(request.mode),
    )
    .await?;
    tx.commit().await.map_err(ProgressError::from)?;
    Ok(Json(CompletionSettingsDto {
        mode: api_mode(mode),
    }))
}

/// Reads the calling student's own live course progress. Students of a published or archived course
/// only.
#[utoipa::path(
    get,
    path = "/courses/{id}/my-progress",
    tag = "progress",
    security(("cookie" = []), ("bearer" = [])),
    params(("id" = Uuid, Path, description = "Course id")),
    responses(
        (status = 200, description = "The caller's course progress", body = MyProgress),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "The caller is not an active student of the course",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 404, description = "No such course, or not visible to the caller",
            body = ProblemDetails, content_type = "application/problem+json"),
    )
)]
async fn get_my_progress(
    State(state): State<ProgressState>,
    actor: Actor,
    Path(course_id): Path<Uuid>,
) -> Result<Json<MyProgress>, ApiError> {
    let mut conn = state.db.acquire().await.map_err(ProgressError::from)?;
    let progress = service::my_progress(&mut conn, &actor, state.grading_scale, course_id).await?;
    Ok(Json(MyProgress {
        mode: api_mode(progress.mode),
        completed_count: progress.completed_count,
        total_count: progress.total_count,
        course_completed: progress.course_completed,
        completed_at: progress.completed_at,
        pass_mark: progress.pass_mark.map(points),
        current_total: progress.current_total.map(points),
        pass_mark_met: progress.pass_mark_met,
    }))
}

/// Reads the staff course progress matrix across active students and visible tracked items.
/// Staff, admins, and unit grants with `view_grades`.
#[utoipa::path(
    get,
    path = "/courses/{id}/progress",
    tag = "progress",
    security(("cookie" = []), ("bearer" = [])),
    params(("id" = Uuid, Path, description = "Course id"), CourseProgressQuery),
    responses(
        (status = 200, description = "The course progress matrix", body = CourseProgressMatrix),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "The caller may see the course but not student progress",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 404, description = "No such course, or not visible to the caller",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 422, description = "Invalid query filters", body = ProblemDetails,
            content_type = "application/problem+json"),
    )
)]
async fn get_course_progress(
    State(state): State<ProgressState>,
    actor: Actor,
    Path(course_id): Path<Uuid>,
    ValidQuery(query): ValidQuery<CourseProgressQuery>,
) -> Result<Json<CourseProgressMatrix>, ApiError> {
    let filter = model::CourseProgressFilter {
        q: query
            .q
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        status: domain_filter_status(query.status.unwrap_or_default()),
    };
    let mut tx = state.db.begin().await.map_err(ProgressError::from)?;
    sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(ProgressError::from)?;
    let matrix =
        service::course_progress(&mut tx, &actor, state.grading_scale, course_id, filter).await?;
    Ok(Json(CourseProgressMatrix {
        mode: api_mode(matrix.mode),
        pass_mark: matrix.pass_mark.map(points),
        items: matrix
            .items
            .into_iter()
            .map(|item| ProgressItemColumn {
                id: item.id,
                module_id: item.module_id,
                title: item.title,
                item_type: item.item_type,
                completion_policy: api_completion_policy(item.completion_policy),
            })
            .collect(),
        students: matrix
            .students
            .into_iter()
            .map(|student| ProgressStudentRow {
                student_id: student.student_id,
                name: student.name,
                surname: student.surname,
                completed_count: student.completed_count,
                total_count: student.total_count,
                course_completed: student.course_completed,
                completed_at: student.completed_at,
                current_total: student.current_total.map(points),
                pass_mark_met: student.pass_mark_met,
                items: student
                    .items
                    .into_iter()
                    .map(|cell| ProgressCell {
                        item_id: cell.item_id,
                        done: cell.done,
                        completed_at: cell.completed_at,
                    })
                    .collect(),
            })
            .collect(),
    }))
}
