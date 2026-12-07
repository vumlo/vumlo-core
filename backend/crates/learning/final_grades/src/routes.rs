//! HTTP edge of `final_grades`: extractors, DTO mapping, OpenAPI annotations. Writes open the
//! transaction, call one service function, and commit; reads use a pooled connection, except the
//! staff board which reads from a single `REPEATABLE READ, READ ONLY` snapshot.

use access::{Actor, ActorSource};
use api_types::{
    ApplyPeriodPresetRequest, ApplySuggestedRequest, ApplySuggestedResponse, CreatePeriodRequest,
    FinalGradeActionDto, FinalGradeBoardResponse, FinalGradeBoardRowDto, FinalGradeCellDto,
    FinalGradeHistoryEntryDto, FinalGradeSuggestionDto, FinalStatusDto, GradeActor,
    GradingPeriodDto, MyCourseFinalGradesResponse, MyFinalGradesCourseEntryDto,
    MyFinalGradesResponse, Page, PageQuery, PeriodPresetKind, PeriodSourceDto, ProblemDetails,
    PublishFinalGradesRequest, PublishGradesResponse, ReorderPeriodsRequest, SaveFinalGradeRequest,
    StudentPeriodFinalGradeDto, UpdatePeriodRequest,
};
use axum::Json;
use axum::extract::{FromRef, Path, State};
use axum::http::StatusCode;
use sqlx::types::Decimal;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;
use vumlo_config::GradingScale;

use common::{ApiError, PageParams, ValidJson, ValidQuery};

use crate::FinalGradesState;
use crate::model::{
    CreatePeriodInput, FinalGradeAction, FinalGradeCell, FinalGradeInput, FinalStatus, Period,
    PeriodPreset, PeriodSource, StudentPeriodFinalGrade, UpdatePeriodPatch,
};
use crate::service::{self, FinalGradesError};
use crate::suggest::Suggestion;

pub fn router<S>() -> OpenApiRouter<S>
where
    S: ActorSource + Clone + 'static,
    FinalGradesState: FromRef<S>,
{
    OpenApiRouter::new()
        .routes(routes!(get_periods, post_period))
        .routes(routes!(post_period_preset))
        .routes(routes!(patch_period, delete_period))
        .routes(routes!(put_periods_order))
        .routes(routes!(get_board))
        .routes(routes!(put_draft_final_grade))
        .routes(routes!(post_apply_suggested))
        .routes(routes!(post_publish_final_grades))
        .routes(routes!(get_final_grade_history))
        .routes(routes!(get_my_final_grades))
        .routes(routes!(get_me_final_grades))
}

impl From<FinalGradesError> for ApiError {
    fn from(error: FinalGradesError) -> Self {
        match error {
            FinalGradesError::Forbidden(policy) => policy.into(),
            FinalGradesError::Invalid(problems) => Self::Unprocessable {
                detail: "the request has invalid fields".to_owned(),
                errors: problems
                    .into_iter()
                    .map(|problem| api_types::FieldError {
                        field: problem.field.to_owned(),
                        message: problem.message,
                    })
                    .collect(),
            },
            FinalGradesError::CourseNotFound
            | FinalGradesError::PeriodNotFound
            | FinalGradesError::StudentNotFound => Self::NotFound,
            FinalGradesError::StudentsNotInCourse(positions) => Self::Unprocessable {
                detail: "the request has invalid fields".to_owned(),
                errors: positions
                    .into_iter()
                    .map(|position| api_types::FieldError {
                        field: format!("student_ids[{position}]"),
                        message: "is not a current student of the course".to_owned(),
                    })
                    .collect(),
            },
            FinalGradesError::StudentFormer => Self::Conflict(
                "the student is no longer on the roster, their final grades are read-only",
            ),
            FinalGradesError::PeriodsAlreadyExist => {
                Self::Conflict("periods already exist for this course")
            }
            FinalGradesError::PeriodHasGrades => Self::Conflict("this period has final grades"),
            FinalGradesError::PeriodIsReferenced => {
                Self::Conflict("this period is referenced by a rollup period")
            }
            FinalGradesError::ReferencedPeriodCannotRollup => {
                Self::Conflict("a period referenced by a rollup period cannot become a rollup")
            }
            FinalGradesError::Teaching(e) => e.into(),
            FinalGradesError::Gradebook(e) => e.into(),
            FinalGradesError::Events(e) => e.into(),
            FinalGradesError::Db(e) => Self::from_db("final_grades", &e),
        }
    }
}

fn api_grading_scale(scale: GradingScale) -> api_types::GradingScale {
    match scale {
        GradingScale::Twelve => api_types::GradingScale::Twelve,
        GradingScale::Hundred => api_types::GradingScale::Hundred,
    }
}

fn format_points(value: Decimal) -> String {
    format!("{value:.2}")
}

fn format_score(scale: GradingScale, value: Decimal) -> String {
    match scale {
        GradingScale::Twelve => value.normalize().to_string(),
        GradingScale::Hundred => format_points(value),
    }
}

fn format_suggested_score(value: Decimal) -> String {
    value.normalize().to_string()
}

fn api_period_source(source: PeriodSource) -> PeriodSourceDto {
    match source {
        PeriodSource::WholeCourse => PeriodSourceDto::WholeCourse,
        PeriodSource::Modules => PeriodSourceDto::Modules,
        PeriodSource::Periods => PeriodSourceDto::Periods,
    }
}

fn domain_period_source(source: PeriodSourceDto) -> PeriodSource {
    match source {
        PeriodSourceDto::WholeCourse => PeriodSource::WholeCourse,
        PeriodSourceDto::Modules => PeriodSource::Modules,
        PeriodSourceDto::Periods => PeriodSource::Periods,
    }
}

fn api_final_status(status: FinalStatus) -> FinalStatusDto {
    match status {
        FinalStatus::NotAttested => FinalStatusDto::NotAttested,
        FinalStatus::Exempt => FinalStatusDto::Exempt,
        FinalStatus::Passed => FinalStatusDto::Passed,
        FinalStatus::Failed => FinalStatusDto::Failed,
    }
}

fn domain_final_status(status: FinalStatusDto) -> FinalStatus {
    match status {
        FinalStatusDto::NotAttested => FinalStatus::NotAttested,
        FinalStatusDto::Exempt => FinalStatus::Exempt,
        FinalStatusDto::Passed => FinalStatus::Passed,
        FinalStatusDto::Failed => FinalStatus::Failed,
    }
}

fn domain_preset(preset: PeriodPresetKind) -> PeriodPreset {
    match preset {
        PeriodPresetKind::SchoolYear => PeriodPreset::SchoolYear,
        PeriodPresetKind::SingleFinal => PeriodPreset::SingleFinal,
    }
}

fn api_grade_action(action: FinalGradeAction) -> FinalGradeActionDto {
    match action {
        FinalGradeAction::SaveDraft => FinalGradeActionDto::SaveDraft,
        FinalGradeAction::ApplySuggested => FinalGradeActionDto::ApplySuggested,
        FinalGradeAction::Publish => FinalGradeActionDto::Publish,
    }
}

fn api_period(period: Period) -> GradingPeriodDto {
    GradingPeriodDto {
        id: period.id,
        title: period.title,
        position: period.position,
        source: api_period_source(period.source),
        module_ids: period.module_ids,
        source_period_ids: period.source_period_ids,
    }
}

fn api_suggestion(suggestion: Suggestion) -> FinalGradeSuggestionDto {
    FinalGradeSuggestionDto {
        suggested_score: suggestion.suggested_score.map(format_suggested_score),
        raw_suggested: suggestion.raw_suggested.map(format_points),
        passed: suggestion.passed,
        unpublished_drafts: suggestion.unpublished_drafts,
        missing_sources: suggestion.missing_sources,
    }
}

fn api_cell(scale: GradingScale, cell: FinalGradeCell) -> FinalGradeCellDto {
    FinalGradeCellDto {
        period_id: cell.period_id,
        draft_score: cell.draft_score.map(|v| format_score(scale, v)),
        draft_status: cell.draft_status.map(api_final_status),
        draft_comment: cell.draft_comment,
        published_score: cell.published_score.map(|v| format_score(scale, v)),
        published_status: cell.published_status.map(api_final_status),
        published_comment: cell.published_comment,
        published_at: cell.published_at,
        has_unpublished_changes: cell.has_unpublished_changes,
        suggestion: api_suggestion(cell.suggestion),
    }
}

fn api_student_period(
    scale: GradingScale,
    period: StudentPeriodFinalGrade,
) -> StudentPeriodFinalGradeDto {
    StudentPeriodFinalGradeDto {
        period_id: period.period_id,
        period_title: period.period_title,
        position: period.position,
        source: api_period_source(period.source),
        score: period.score.map(|v| format_score(scale, v)),
        status: period.status.map(api_final_status),
        comment: period.comment,
        published_at: period.published_at,
    }
}

fn page_params(query: &PageQuery) -> Result<PageParams, ApiError> {
    Ok(PageParams::new(query.cursor.as_deref(), query.limit)?)
}

/// Lists grading periods of a course (`ViewFinalGrades`).
#[utoipa::path(
    get,
    path = "/courses/{id}/final-grades/periods",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    params(("id" = Uuid, Path, description = "Course id")),
    responses(
        (status = 200, description = "Grading periods of the course", body = Vec<GradingPeriodDto>),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "Not allowed", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 404, description = "No such course, or not visible to the caller",
            body = ProblemDetails, content_type = "application/problem+json"),
    )
)]
async fn get_periods(
    State(state): State<FinalGradesState>,
    actor: Actor,
    Path(course_id): Path<Uuid>,
) -> Result<Json<Vec<GradingPeriodDto>>, ApiError> {
    let mut conn = state.db.acquire().await.map_err(FinalGradesError::from)?;
    let periods = service::list_periods(&mut conn, &actor, course_id).await?;
    Ok(Json(periods.into_iter().map(api_period).collect()))
}

/// Creates a grading period in a course (`ManageFinalGrades`; not on archived courses).
#[utoipa::path(
    post,
    path = "/courses/{id}/final-grades/periods",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    params(("id" = Uuid, Path, description = "Course id")),
    request_body = CreatePeriodRequest,
    responses(
        (status = 201, description = "Created grading period", body = GradingPeriodDto),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "Not allowed", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 404, description = "No such course, or not visible to the caller",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 409, description = "The course is archived", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 422, description = "Invalid period scope or title", body = ProblemDetails,
            content_type = "application/problem+json"),
    )
)]
async fn post_period(
    State(state): State<FinalGradesState>,
    actor: Actor,
    Path(course_id): Path<Uuid>,
    ValidJson(request): ValidJson<CreatePeriodRequest>,
) -> Result<(StatusCode, Json<GradingPeriodDto>), ApiError> {
    let input = CreatePeriodInput {
        title: request.title,
        source: domain_period_source(request.source),
        module_ids: request.module_ids,
        source_period_ids: request.source_period_ids,
    };
    let mut tx = state.db.begin().await.map_err(FinalGradesError::from)?;
    let period = service::create_period(&mut tx, &actor, course_id, input).await?;
    tx.commit().await.map_err(FinalGradesError::from)?;
    Ok((StatusCode::CREATED, Json(api_period(period))))
}

/// Applies a one-click grading period preset when the course has 0 periods (`ManageFinalGrades`).
#[utoipa::path(
    post,
    path = "/courses/{id}/final-grades/periods/preset",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    params(("id" = Uuid, Path, description = "Course id")),
    request_body = ApplyPeriodPresetRequest,
    responses(
        (status = 201, description = "Created grading periods", body = Vec<GradingPeriodDto>),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "Not allowed", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 404, description = "No such course, or not visible to the caller",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 409, description = "Periods already exist or the course is archived",
            body = ProblemDetails, content_type = "application/problem+json"),
    )
)]
async fn post_period_preset(
    State(state): State<FinalGradesState>,
    actor: Actor,
    Path(course_id): Path<Uuid>,
    ValidJson(request): ValidJson<ApplyPeriodPresetRequest>,
) -> Result<(StatusCode, Json<Vec<GradingPeriodDto>>), ApiError> {
    let mut tx = state.db.begin().await.map_err(FinalGradesError::from)?;
    let periods =
        service::apply_preset(&mut tx, &actor, course_id, domain_preset(request.preset)).await?;
    tx.commit().await.map_err(FinalGradesError::from)?;
    Ok((
        StatusCode::CREATED,
        Json(periods.into_iter().map(api_period).collect()),
    ))
}

/// Updates a grading period's title, source scope, or position (`ManageFinalGrades`).
#[utoipa::path(
    patch,
    path = "/courses/{id}/final-grades/periods/{period_id}",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    params(
        ("id" = Uuid, Path, description = "Course id"),
        ("period_id" = Uuid, Path, description = "Grading period id"),
    ),
    request_body = UpdatePeriodRequest,
    responses(
        (status = 200, description = "Updated grading period", body = GradingPeriodDto),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "Not allowed", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 404, description = "Course or period not found", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 409, description = "Course is archived or referenced child cannot become a rollup",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 422, description = "Invalid period fields or scope", body = ProblemDetails,
            content_type = "application/problem+json"),
    )
)]
async fn patch_period(
    State(state): State<FinalGradesState>,
    actor: Actor,
    Path((course_id, period_id)): Path<(Uuid, Uuid)>,
    ValidJson(request): ValidJson<UpdatePeriodRequest>,
) -> Result<Json<GradingPeriodDto>, ApiError> {
    let patch = UpdatePeriodPatch {
        title: request.title,
        source: request.source.map(domain_period_source),
        module_ids: request.module_ids,
        source_period_ids: request.source_period_ids,
        position: request.position,
    };
    let mut tx = state.db.begin().await.map_err(FinalGradesError::from)?;
    let period = service::update_period(&mut tx, &actor, course_id, period_id, patch).await?;
    tx.commit().await.map_err(FinalGradesError::from)?;
    Ok(Json(api_period(period)))
}

/// Deletes an empty, unreferenced grading period (`ManageFinalGrades`).
#[utoipa::path(
    delete,
    path = "/courses/{id}/final-grades/periods/{period_id}",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    params(
        ("id" = Uuid, Path, description = "Course id"),
        ("period_id" = Uuid, Path, description = "Grading period id"),
    ),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "Not allowed", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 404, description = "Course or period not found", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 409, description = "Period has grades, is referenced by a rollup, or course is archived",
            body = ProblemDetails, content_type = "application/problem+json"),
    )
)]
async fn delete_period(
    State(state): State<FinalGradesState>,
    actor: Actor,
    Path((course_id, period_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, ApiError> {
    let mut tx = state.db.begin().await.map_err(FinalGradesError::from)?;
    service::delete_period(&mut tx, &actor, course_id, period_id).await?;
    tx.commit().await.map_err(FinalGradesError::from)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Reorders all grading periods of a course (`ManageFinalGrades`).
#[utoipa::path(
    put,
    path = "/courses/{id}/final-grades/periods/order",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    params(("id" = Uuid, Path, description = "Course id")),
    request_body = ReorderPeriodsRequest,
    responses(
        (status = 200, description = "Reordered grading periods", body = Vec<GradingPeriodDto>),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "Not allowed", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 404, description = "No such course, or not visible to the caller",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 409, description = "The course is archived", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 422, description = "Must list every period of the course once",
            body = ProblemDetails, content_type = "application/problem+json"),
    )
)]
async fn put_periods_order(
    State(state): State<FinalGradesState>,
    actor: Actor,
    Path(course_id): Path<Uuid>,
    ValidJson(request): ValidJson<ReorderPeriodsRequest>,
) -> Result<Json<Vec<GradingPeriodDto>>, ApiError> {
    let mut tx = state.db.begin().await.map_err(FinalGradesError::from)?;
    let periods = service::reorder_periods(&mut tx, &actor, course_id, request.period_ids).await?;
    tx.commit().await.map_err(FinalGradesError::from)?;
    Ok(Json(periods.into_iter().map(api_period).collect()))
}

/// Reads the staff final-grades board with suggestions (`ViewFinalGrades`), cursor-paginated over
/// students by surname, name, and id.
#[utoipa::path(
    get,
    path = "/courses/{id}/final-grades",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    params(("id" = Uuid, Path, description = "Course id"), PageQuery),
    responses(
        (status = 200, description = "A page of students with final-grade cells and suggestions",
            body = FinalGradeBoardResponse),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "Not allowed", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 404, description = "No such course, or not visible to the caller",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 422, description = "Invalid cursor", body = ProblemDetails,
            content_type = "application/problem+json"),
    )
)]
async fn get_board(
    State(state): State<FinalGradesState>,
    actor: Actor,
    Path(course_id): Path<Uuid>,
    ValidQuery(query): ValidQuery<PageQuery>,
) -> Result<Json<FinalGradeBoardResponse>, ApiError> {
    let page = page_params(&query)?;
    let mut tx = state.db.begin().await.map_err(FinalGradesError::from)?;
    sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(FinalGradesError::from)?;
    let result = service::board(&mut tx, &actor, state.grading_scale, course_id, page).await?;
    let scale = result.grading_scale;
    Ok(Json(FinalGradeBoardResponse {
        periods: result.periods.into_iter().map(api_period).collect(),
        grading_scale: api_grading_scale(scale),
        target: result.target.map(format_points),
        pass_mark: result.pass_mark.map(format_points),
        rows: result
            .rows
            .into_iter()
            .map(|row| FinalGradeBoardRowDto {
                user_id: row.user_id,
                name: row.name,
                surname: row.surname,
                former: row.former,
                cells: row
                    .cells
                    .into_iter()
                    .map(|cell| api_cell(scale, cell))
                    .collect(),
            })
            .collect(),
        next_cursor: result.next.map(|id| id.to_string()),
    }))
}

/// Saves or clears a draft final grade for one active student in one period (`ManageFinalGrades`).
#[utoipa::path(
    put,
    path = "/courses/{id}/final-grades/periods/{period_id}/students/{student_id}",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    params(
        ("id" = Uuid, Path, description = "Course id"),
        ("period_id" = Uuid, Path, description = "Grading period id"),
        ("student_id" = Uuid, Path, description = "Active student user id"),
    ),
    request_body = SaveFinalGradeRequest,
    responses(
        (status = 200, description = "Updated draft cell", body = FinalGradeCellDto),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "Not allowed", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 404, description = "Course, period, or student not found", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 409, description = "Course is archived or student is a former student",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 422, description = "Invalid score, status, or comment", body = ProblemDetails,
            content_type = "application/problem+json"),
    )
)]
async fn put_draft_final_grade(
    State(state): State<FinalGradesState>,
    actor: Actor,
    Path((course_id, period_id, student_id)): Path<(Uuid, Uuid, Uuid)>,
    ValidJson(request): ValidJson<SaveFinalGradeRequest>,
) -> Result<Json<FinalGradeCellDto>, ApiError> {
    let input = FinalGradeInput {
        score: request.score,
        status: request.status.map(domain_final_status),
        comment: request.comment,
    };
    let mut tx = state.db.begin().await.map_err(FinalGradesError::from)?;
    let cell = service::save_draft(
        &mut tx,
        &actor,
        state.grading_scale,
        course_id,
        period_id,
        student_id,
        input,
    )
    .await?;
    tx.commit().await.map_err(FinalGradesError::from)?;
    Ok(Json(api_cell(state.grading_scale, cell)))
}

/// Bulk-applies system suggestions into draft final-grade cells (`ManageFinalGrades`).
#[utoipa::path(
    post,
    path = "/courses/{id}/final-grades/periods/{period_id}/apply-suggested",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    params(
        ("id" = Uuid, Path, description = "Course id"),
        ("period_id" = Uuid, Path, description = "Grading period id"),
    ),
    request_body = ApplySuggestedRequest,
    responses(
        (status = 200, description = "Applied and skipped counts", body = ApplySuggestedResponse),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "Not allowed", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 404, description = "Course or period not found", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 409, description = "The course is archived", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 422, description = "A listed student is not an active student of the course",
            body = ProblemDetails, content_type = "application/problem+json"),
    )
)]
async fn post_apply_suggested(
    State(state): State<FinalGradesState>,
    actor: Actor,
    Path((course_id, period_id)): Path<(Uuid, Uuid)>,
    ValidJson(request): ValidJson<ApplySuggestedRequest>,
) -> Result<Json<ApplySuggestedResponse>, ApiError> {
    let mut tx = state.db.begin().await.map_err(FinalGradesError::from)?;
    let result = service::apply_suggested(
        &mut tx,
        &actor,
        state.grading_scale,
        course_id,
        period_id,
        request.student_ids,
        request.overwrite,
    )
    .await?;
    tx.commit().await.map_err(FinalGradesError::from)?;
    Ok(Json(ApplySuggestedResponse {
        applied_count: result.applied_count,
        skipped_count: result.skipped_count,
    }))
}

/// Publishes draft final grades for one period (`ManageFinalGrades`), emitting
/// `final_grade.published` only when a student's published grade becomes non-empty.
#[utoipa::path(
    post,
    path = "/courses/{id}/final-grades/periods/{period_id}/publish",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    params(
        ("id" = Uuid, Path, description = "Course id"),
        ("period_id" = Uuid, Path, description = "Grading period id"),
    ),
    request_body = PublishFinalGradesRequest,
    responses(
        (status = 200, description = "Student ids whose published final grade changed",
            body = PublishGradesResponse),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "Not allowed", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 404, description = "Course or period not found", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 409, description = "The course is archived", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 422, description = "A listed student is not an active student of the course",
            body = ProblemDetails, content_type = "application/problem+json"),
    )
)]
async fn post_publish_final_grades(
    State(state): State<FinalGradesState>,
    actor: Actor,
    Path((course_id, period_id)): Path<(Uuid, Uuid)>,
    ValidJson(request): ValidJson<PublishFinalGradesRequest>,
) -> Result<Json<PublishGradesResponse>, ApiError> {
    let mut tx = state.db.begin().await.map_err(FinalGradesError::from)?;
    let published =
        service::publish_final_grades(&mut tx, &actor, course_id, period_id, request.student_ids)
            .await?;
    tx.commit().await.map_err(FinalGradesError::from)?;
    Ok(Json(PublishGradesResponse { published }))
}

/// Lists immutable history entries for one `(period, student)` cell, newest first
/// (`ViewFinalGrades`).
#[utoipa::path(
    get,
    path = "/courses/{id}/final-grades/periods/{period_id}/students/{student_id}/history",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    params(
        ("id" = Uuid, Path, description = "Course id"),
        ("period_id" = Uuid, Path, description = "Grading period id"),
        ("student_id" = Uuid, Path, description = "Student user id"),
        PageQuery,
    ),
    responses(
        (status = 200, description = "A page of history entries",
            body = Page<FinalGradeHistoryEntryDto>),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "Not allowed", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 404, description = "Course or period not found", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 422, description = "Invalid cursor", body = ProblemDetails,
            content_type = "application/problem+json"),
    )
)]
async fn get_final_grade_history(
    State(state): State<FinalGradesState>,
    actor: Actor,
    Path((course_id, period_id, student_id)): Path<(Uuid, Uuid, Uuid)>,
    ValidQuery(query): ValidQuery<PageQuery>,
) -> Result<Json<Page<FinalGradeHistoryEntryDto>>, ApiError> {
    let page = page_params(&query)?;
    let mut conn = state.db.acquire().await.map_err(FinalGradesError::from)?;
    let history =
        service::grade_history(&mut conn, &actor, course_id, period_id, student_id, page).await?;
    let scale = state.grading_scale;
    Ok(Json(Page {
        items: history
            .items
            .into_iter()
            .map(|entry| FinalGradeHistoryEntryDto {
                id: entry.id,
                action: api_grade_action(entry.action),
                score: entry.score.map(|v| format_score(scale, v)),
                status: entry.status.map(api_final_status),
                comment: entry.comment,
                actor: entry.actor.map(|actor| GradeActor {
                    user_id: actor.user_id,
                    name: actor.name,
                    surname: actor.surname,
                }),
                at: entry.at,
            })
            .collect(),
        next_cursor: history.next.map(|id| id.to_string()),
    }))
}

/// Reads the caller's published final grades in one course (active or former student). Never
/// includes draft fields.
#[utoipa::path(
    get,
    path = "/courses/{id}/my-final-grades",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    params(("id" = Uuid, Path, description = "Course id")),
    responses(
        (status = 200, description = "The caller's published final grades in the course",
            body = MyCourseFinalGradesResponse),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "The caller is not a student of the course",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 404, description = "No such course, or not visible to the caller",
            body = ProblemDetails, content_type = "application/problem+json"),
    )
)]
async fn get_my_final_grades(
    State(state): State<FinalGradesState>,
    actor: Actor,
    Path(course_id): Path<Uuid>,
) -> Result<Json<MyCourseFinalGradesResponse>, ApiError> {
    let mut conn = state.db.acquire().await.map_err(FinalGradesError::from)?;
    let mine = service::my_final_grades(&mut conn, &actor, state.grading_scale, course_id).await?;
    let scale = mine.grading_scale;
    Ok(Json(MyCourseFinalGradesResponse {
        course_id: mine.course_id,
        grading_scale: api_grading_scale(scale),
        target: mine.target.map(format_points),
        periods: mine
            .periods
            .into_iter()
            .map(|p| api_student_period(scale, p))
            .collect(),
    }))
}

/// Reads the caller's published final grades across all open and former courses (`/grades`
/// overview). Never includes draft fields.
#[utoipa::path(
    get,
    path = "/me/final-grades",
    tag = "final_grades",
    security(("cookie" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Published final grades across the caller's courses",
            body = MyFinalGradesResponse),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
    )
)]
async fn get_me_final_grades(
    State(state): State<FinalGradesState>,
    actor: Actor,
) -> Result<Json<MyFinalGradesResponse>, ApiError> {
    let mut conn = state.db.acquire().await.map_err(FinalGradesError::from)?;
    let courses = service::me_final_grades(&mut conn, &actor, state.grading_scale).await?;
    Ok(Json(MyFinalGradesResponse {
        courses: courses
            .into_iter()
            .map(|course| {
                let scale = course.grading_scale;
                MyFinalGradesCourseEntryDto {
                    course_id: course.course_id,
                    course_title: course.course_title,
                    course_code: course.course_code,
                    term_name: course.term_name,
                    former: course.former,
                    grading_scale: api_grading_scale(scale),
                    target: course.target.map(format_points),
                    periods: course
                        .periods
                        .into_iter()
                        .map(|p| api_student_period(scale, p))
                        .collect(),
                }
            })
            .collect(),
    }))
}
