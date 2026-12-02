use events::{Event, SubscriberError, Subscribers};
use sqlx::PgConnection;
use uuid::Uuid;
use vumlo_config::GradingScale;

use super::repo;
use crate::LearningError;
use content::{self, FactScope};

/// Makes the facts inside `scope` what the sources say now. It holds the scope first and reads the
/// sources after, so a change it had to wait for is in what it reads. It authorizes nothing: it
/// acts on an event, or on the administrator's command.
pub async fn sync(conn: &mut PgConnection, scope: FactScope) -> Result<(), LearningError> {
    content::lock_facts(conn, &scope).await?;
    let sources = repo::sources(conn, &scope).await?;
    content::replace_source_facts(conn, &scope, &sources).await?;
    Ok(())
}

/// Makes the facts of one course, or of everything, from the sources again, and recomputes item
/// and course completion without emitting events (ADR-0093, ADR-0099). The students' own marks
/// stay. It must run in a transaction (it locks the facts table, which `LOCK TABLE` allows only
/// there), and writers wait for it, so it is meant for a quiet moment.
pub async fn rebuild_facts(
    conn: &mut PgConnection,
    scale: GradingScale,
    course_id: Option<Uuid>,
) -> Result<(), LearningError> {
    let scope = course_id.map_or(FactScope::All, FactScope::Course);
    sync(conn, scope.clone()).await?;
    content::rebuild_item_completions(conn, &scope).await?;
    progress::rebuild_course(conn, scale, course_id).await?;
    Ok(())
}

/// The synchronous subscribers of the facts: a submitted attempt and a change of what a student
/// can see of a grade each bring one student on one assignment (and their course completion) up to
/// date.
pub fn subscribers() -> Subscribers {
    Subscribers::new()
        .on("submission.submitted", |conn, event| {
            Box::pin(async move {
                if let Event::SubmissionSubmitted {
                    assignment_id,
                    student_id,
                    course_id,
                    ..
                } = event
                {
                    sync_pair(conn, *course_id, *assignment_id, *student_id).await?;
                }
                Ok(())
            })
        })
        .on("grade.publication_changed", |conn, event| {
            Box::pin(async move {
                if let Event::GradePublicationChanged {
                    assignment_id,
                    student_id,
                    course_id,
                } = event
                {
                    sync_pair(conn, *course_id, *assignment_id, *student_id).await?;
                }
                Ok(())
            })
        })
}

async fn sync_pair(
    conn: &mut PgConnection,
    course_id: Uuid,
    item_id: Uuid,
    student_id: Uuid,
) -> Result<(), SubscriberError> {
    sync(
        conn,
        FactScope::Pair {
            item_id,
            student_id,
        },
    )
    .await
    .map_err(SubscriberError::api)?;
    content::evaluate_item_completion(conn, item_id, student_id)
        .await
        .map_err(SubscriberError::api)?;
    progress::evaluate_student(conn, GradingScale::Hundred, course_id, student_id)
        .await
        .map_err(LearningError::from)
        .map_err(SubscriberError::api)?;
    Ok(())
}
