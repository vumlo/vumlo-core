//! Combined gradebook and published final-grades XLSX export (ADR-0090, ADR-0100).

use sqlx::PgConnection;
use uuid::Uuid;

use crate::LearningError;
use access::Actor;
use final_grades::{self, FinalStatus};
use gradebook::ExportSnapshot;
use gradebook::export::{FinalCell, FinalColumn};

fn final_column_title(period_title: &str) -> String {
    if period_title.eq_ignore_ascii_case("Final") {
        period_title.to_owned()
    } else {
        format!("Final: {period_title}")
    }
}

fn status_label(status: FinalStatus) -> &'static str {
    match status {
        FinalStatus::NotAttested => "Not attested",
        FinalStatus::Exempt => "Exempt",
        FinalStatus::Passed => "Passed",
        FinalStatus::Failed => "Failed",
    }
}

pub(crate) async fn export_parts(
    conn: &mut PgConnection,
    actor: &Actor,
    with_totals: bool,
    course_id: Uuid,
) -> Result<(ExportSnapshot, Vec<FinalColumn>, Vec<Vec<FinalCell>>), LearningError> {
    let snapshot = gradebook::export_snapshot(conn, actor, with_totals, course_id).await?;
    let finals = final_grades::published_for_export(conn, course_id).await?;

    let final_columns: Vec<FinalColumn> = finals
        .periods
        .iter()
        .map(|period| FinalColumn {
            title: final_column_title(&period.title),
        })
        .collect();

    let final_rows: Vec<Vec<FinalCell>> = snapshot
        .rows
        .iter()
        .map(|row| {
            finals
                .periods
                .iter()
                .map(|period| {
                    finals
                        .grades
                        .get(&(row.user_id, period.id))
                        .map(|grade| FinalCell {
                            score: grade.score,
                            status: grade.status.map(|s| status_label(s).to_owned()),
                        })
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect();

    Ok((snapshot, final_columns, final_rows))
}

/// Exports the course gradebook together with published final-grade columns as `(course_title, xlsx_bytes)`.
/// Runs in the caller's read-only `REPEATABLE READ` snapshot transaction (ADR-0090, ADR-0100).
pub async fn export_gradebook(
    conn: &mut PgConnection,
    actor: &Actor,
    with_totals: bool,
    course_id: Uuid,
) -> Result<(String, Vec<u8>), LearningError> {
    let (snapshot, final_columns, final_rows) =
        export_parts(conn, actor, with_totals, course_id).await?;
    let bytes = gradebook::export_workbook(&snapshot, &final_columns, &final_rows)?;
    Ok((snapshot.title, bytes))
}
