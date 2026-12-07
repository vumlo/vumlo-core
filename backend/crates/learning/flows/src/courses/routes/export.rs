//! `GET /courses/{id}/gradebook/export.xlsx` (ADR-0090, ADR-0100).

use api_types::ProblemDetails;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use uuid::Uuid;

use crate::courses::service;
use crate::{LearningError, LearningState};
use access::Actor;
use common::{ApiError, content_disposition};
use vumlo_config::GradingScale;

const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// The gradebook of a course as an Excel workbook, for staff and admins: published marks and
/// published final grades only, with a subtotal per group and the course total (ADR-0090,
/// ADR-0100).
#[utoipa::path(
    get,
    path = "/courses/{id}/gradebook/export.xlsx",
    tag = "gradebook",
    security(("cookie" = []), ("bearer" = [])),
    params(("id" = Uuid, Path, description = "Course id")),
    responses(
        (status = 200, description = "The workbook", content_type = XLSX, body = Vec<u8>),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
        (status = 403, description = "The caller may see the course but not its gradebook",
            body = ProblemDetails, content_type = "application/problem+json"),
        (status = 404, description = "No such course, or not visible to the caller",
            body = ProblemDetails, content_type = "application/problem+json"),
    )
)]
pub async fn export_gradebook(
    State(state): State<LearningState>,
    actor: Actor,
    Path(course_id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let mut tx = state.db.begin().await.map_err(LearningError::from)?;
    sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(LearningError::from)?;
    let with_totals = state.config.institution.grading_scale == GradingScale::Hundred;
    let (title, bytes) = service::export_gradebook(&mut tx, &actor, with_totals, course_id).await?;
    tx.commit().await.map_err(LearningError::from)?;
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(XLSX));
    headers.insert(
        header::CONTENT_DISPOSITION,
        content_disposition(&format!("Gradebook {title}.xlsx"), false),
    );
    // Marks of students: nothing keeps a copy.
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}
