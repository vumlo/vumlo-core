//! Business rules for course completion settings, live evaluation, and progress queries
//! (ADR-0099). Every user-facing function authorizes first, runs on the caller's connection, and
//! never begins or commits a transaction.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use sqlx::types::Decimal;
use uuid::Uuid;

use access::{self, AccessError, Action, Actor, CourseAccess};
use common::like_pattern;
use content::{self, ContentError, FactScope};
use events::{self, AuditEntry, Event, EventsError};
use gradebook::{self, GradebookError};
use teaching::{self, TeachingError};
use vumlo_config::GradingScale;

use super::model::{
    CompletionMode, CourseProgress, CourseProgressFilter, MyProgress, ProgressCell,
    ProgressStudent, StudentProgressSummary, is_course_complete, matches_status,
};
use super::repo;

#[derive(Debug, thiserror::Error)]
pub enum ProgressError {
    #[error(transparent)]
    Forbidden(#[from] AccessError),
    #[error("course not found")]
    CourseNotFound,
    #[error("{message}")]
    InvalidMode {
        field: &'static str,
        message: &'static str,
    },
    #[error(transparent)]
    Teaching(TeachingError),
    #[error(transparent)]
    Content(#[from] ContentError),
    #[error(transparent)]
    Gradebook(#[from] GradebookError),
    #[error(transparent)]
    Events(#[from] EventsError),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

async fn course_access(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
) -> Result<CourseAccess, ProgressError> {
    teaching::course_access(conn, actor, course_id)
        .await
        .map_err(|error| match error {
            TeachingError::CourseNotFound => ProgressError::CourseNotFound,
            other => ProgressError::Teaching(other),
        })
}

fn student_total(
    pass_mark: Option<Decimal>,
    totals: &HashMap<Uuid, Decimal>,
    student_id: Uuid,
) -> Option<Decimal> {
    pass_mark.map(|_| totals.get(&student_id).copied().unwrap_or(Decimal::ZERO))
}

async fn pass_mark_and_totals(
    conn: &mut PgConnection,
    scale: GradingScale,
    course_id: Uuid,
    mode: CompletionMode,
) -> Result<(Option<Decimal>, HashMap<Uuid, Decimal>), ProgressError> {
    if mode != CompletionMode::AllTrackedAndPassMark {
        return Ok((None, HashMap::new()));
    }
    let pass_mark = gradebook::course_pass_mark(conn, scale, course_id).await?;
    let totals = if pass_mark.is_some() {
        gradebook::published_totals(conn, scale, course_id).await?
    } else {
        HashMap::new()
    };
    Ok((pass_mark, totals))
}

async fn apply_student_completion(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_id: Uuid,
    now_met: bool,
    emit_events: bool,
) -> Result<(), ProgressError> {
    let existing = repo::find_completion(conn, course_id, student_id).await?;
    if now_met {
        let newly_announced = existing
            .as_ref()
            .is_none_or(|row| row.completed_announced_at.is_none());
        let needs_write = existing
            .as_ref()
            .is_none_or(|row| row.completed_at.is_none() || row.completed_announced_at.is_none());
        if needs_write {
            repo::mark_course_completed(conn, course_id, student_id).await?;
        }
        if emit_events && newly_announced {
            events::emit(
                conn,
                Event::CourseCompleted {
                    course_id,
                    student_id,
                },
            )
            .await?;
        }
    } else if existing.is_some_and(|row| row.completed_at.is_some()) {
        repo::clear_course_completed(conn, course_id, student_id).await?;
    }
    Ok(())
}

async fn evaluate_course_roster(
    conn: &mut PgConnection,
    scale: GradingScale,
    course_id: Uuid,
    emit_events: bool,
) -> Result<(), ProgressError> {
    let students = repo::active_student_ids(conn, course_id).await?;
    for student_id in &students {
        repo::lock_progress_student(conn, course_id, *student_id).await?;
    }
    repo::clear_inactive_student_completions(conn, course_id, &students).await?;

    let mode = repo::course_mode(conn, course_id).await?;
    if mode == CompletionMode::Off {
        repo::clear_course_completions_in_off_mode(conn, course_id).await?;
        return Ok(());
    }

    let tracked_count = repo::visible_tracked_item_count(conn, course_id).await?;
    let completed_counts: HashMap<Uuid, i64> =
        repo::student_completed_counts(conn, course_id, None)
            .await?
            .into_iter()
            .map(|row| (row.student_id, row.completed_count))
            .collect();
    let (pass_mark, totals) = pass_mark_and_totals(conn, scale, course_id, mode).await?;

    for student_id in students {
        let completed_count = completed_counts.get(&student_id).copied().unwrap_or(0);
        let current_total = student_total(pass_mark, &totals, student_id);
        let now_met = is_course_complete(
            mode,
            tracked_count,
            completed_count,
            pass_mark,
            current_total,
        );
        apply_student_completion(conn, course_id, student_id, now_met, emit_events).await?;
    }
    Ok(())
}

/// The course's completion mode (`all_tracked` when no row exists yet).
pub async fn course_mode(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<CompletionMode, ProgressError> {
    Ok(repo::course_mode(conn, course_id).await?)
}

/// Whether the course currently uses `all_tracked_and_pass_mark`.
pub async fn has_pass_mark_mode(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<bool, ProgressError> {
    Ok(repo::course_mode(conn, course_id).await? == CompletionMode::AllTrackedAndPassMark)
}

/// Serializes `progress.course_settings` updates against `gradebook` `pass_mark` writes for one
/// course until the transaction ends.
pub async fn lock_settings(conn: &mut PgConnection, course_id: Uuid) -> Result<(), ProgressError> {
    repo::lock_settings(conn, course_id).await?;
    Ok(())
}

/// Reads the completion mode of a course the caller can view (`Action::ViewCourse`).
pub async fn get_completion_settings(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
) -> Result<CompletionMode, ProgressError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ViewCourse(access))?;
    course_mode(conn, course_id).await
}

/// Replaces the completion mode of a course (`Action::ManageProgress`), validating `pass_mark`
/// coupling, recording implicit access, and requesting a course-wide completion recheck.
pub async fn update_completion_settings(
    conn: &mut PgConnection,
    actor: &Actor,
    scale: GradingScale,
    course_id: Uuid,
    mode: CompletionMode,
) -> Result<CompletionMode, ProgressError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ManageProgress(access))?;
    if mode == CompletionMode::AllTrackedAndPassMark && scale == GradingScale::Twelve {
        return Err(ProgressError::InvalidMode {
            field: "mode",
            message: "all_tracked_and_pass_mark requires the hundred grading scale",
        });
    }
    repo::lock_settings(conn, course_id).await?;
    if mode == CompletionMode::AllTrackedAndPassMark
        && gradebook::course_pass_mark(conn, scale, course_id)
            .await?
            .is_none()
    {
        return Err(ProgressError::InvalidMode {
            field: "mode",
            message: "all_tracked_and_pass_mark requires a gradebook pass mark",
        });
    }
    repo::save_course_mode(conn, course_id, mode).await?;
    events::audit_implicit(
        conn,
        actor,
        access,
        AuditEntry {
            action: "course.completion_settings",
            resource_type: "course",
            resource_id: course_id,
            meta: json!({ "mode": mode.as_str() }),
        },
    )
    .await?;
    events::emit(conn, Event::CourseProgressRecheck { course_id }).await?;
    Ok(mode)
}

/// The calling student's live progress in a published or archived course (`Action::ViewOwnProgress`).
pub async fn my_progress(
    conn: &mut PgConnection,
    actor: &Actor,
    scale: GradingScale,
    course_id: Uuid,
) -> Result<MyProgress, ProgressError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ViewOwnProgress(access))?;
    let mode = repo::course_mode(conn, course_id).await?;
    if mode == CompletionMode::Off {
        return Ok(MyProgress {
            mode,
            completed_count: 0,
            total_count: 0,
            course_completed: false,
            completed_at: None,
            pass_mark: None,
            current_total: None,
            pass_mark_met: None,
        });
    }

    let counts = repo::student_item_counts(conn, course_id, actor.user_id()).await?;
    let (pass_mark, totals) = pass_mark_and_totals(conn, scale, course_id, mode).await?;
    let current_total = student_total(pass_mark, &totals, actor.user_id());
    let pass_mark_met = match (pass_mark, current_total) {
        (Some(mark), Some(total)) => Some(total >= mark),
        _ => None,
    };
    let course_completed = is_course_complete(
        mode,
        counts.tracked_count,
        counts.completed_count,
        pass_mark,
        current_total,
    );
    let completed_at = if course_completed {
        repo::find_completion(conn, course_id, actor.user_id())
            .await?
            .and_then(|row| row.completed_at)
    } else {
        None
    };

    Ok(MyProgress {
        mode,
        completed_count: counts.completed_count,
        total_count: counts.tracked_count,
        course_completed,
        completed_at,
        pass_mark,
        current_total,
        pass_mark_met,
    })
}

struct StudentOutcome {
    current_total: Option<Decimal>,
    pass_mark_met: Option<bool>,
    course_completed: bool,
    completed_at: Option<DateTime<Utc>>,
}

struct CourseEvalContext {
    mode: CompletionMode,
    open_regular_course: bool,
    total_count: i64,
    pass_mark: Option<Decimal>,
    totals: HashMap<Uuid, Decimal>,
    completion_map: HashMap<Uuid, DateTime<Utc>>,
}

async fn course_eval_context(
    conn: &mut PgConnection,
    scale: GradingScale,
    course_id: Uuid,
    mode: CompletionMode,
    total_count: i64,
    student_ids: &[Uuid],
) -> Result<CourseEvalContext, ProgressError> {
    let open_regular_course = repo::is_open_regular_course(conn, course_id).await?;
    let (pass_mark, totals) = pass_mark_and_totals(conn, scale, course_id, mode).await?;
    let completion_map: HashMap<Uuid, DateTime<Utc>> = if student_ids.is_empty() {
        HashMap::new()
    } else {
        repo::course_completions_for(conn, course_id, student_ids)
            .await?
            .into_iter()
            .map(|row| (row.student_id, row.completed_at))
            .collect()
    };
    Ok(CourseEvalContext {
        mode,
        open_regular_course,
        total_count,
        pass_mark,
        totals,
        completion_map,
    })
}

impl CourseEvalContext {
    fn evaluate(&self, student_id: Uuid, completed_count: i64) -> StudentOutcome {
        let current_total = student_total(self.pass_mark, &self.totals, student_id);
        let pass_mark_met = match (self.pass_mark, current_total) {
            (Some(mark), Some(total)) => Some(total >= mark),
            _ => None,
        };
        let course_completed = self.open_regular_course
            && is_course_complete(
                self.mode,
                self.total_count,
                completed_count,
                self.pass_mark,
                current_total,
            );
        let completed_at = if course_completed {
            self.completion_map.get(&student_id).copied()
        } else {
            None
        };
        StudentOutcome {
            current_total,
            pass_mark_met,
            course_completed,
            completed_at,
        }
    }
}

/// The staff progress matrix across active students and visible tracked items (`Action::ViewProgress`).
pub async fn course_progress(
    conn: &mut PgConnection,
    actor: &Actor,
    scale: GradingScale,
    course_id: Uuid,
    filter: CourseProgressFilter,
) -> Result<CourseProgress, ProgressError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ViewProgress(access))?;

    let mode = repo::course_mode(conn, course_id).await?;
    let pattern = filter
        .q
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(like_pattern);
    let active_students =
        repo::active_students_matching(conn, course_id, pattern.as_deref()).await?;

    if mode == CompletionMode::Off {
        let students = active_students
            .into_iter()
            .filter(|_| matches_status(filter.status, false, 0))
            .map(|student| ProgressStudent {
                student_id: student.student_id,
                name: student.name,
                surname: student.surname,
                completed_count: 0,
                total_count: 0,
                course_completed: false,
                completed_at: None,
                current_total: None,
                pass_mark_met: None,
                items: Vec::new(),
            })
            .collect();
        return Ok(CourseProgress {
            mode,
            pass_mark: None,
            items: Vec::new(),
            students,
        });
    }

    let items = repo::visible_tracked_items(conn, course_id).await?;
    let item_ids: Vec<Uuid> = items.iter().map(|item| item.id).collect();
    let student_ids: Vec<Uuid> = active_students
        .iter()
        .map(|student| student.student_id)
        .collect();

    let fact_map: HashMap<(Uuid, Uuid), DateTime<Utc>> =
        if item_ids.is_empty() || student_ids.is_empty() {
            HashMap::new()
        } else {
            repo::item_completions_for(conn, &item_ids, &student_ids)
                .await?
                .into_iter()
                .map(|row| ((row.student_id, row.item_id), row.completed_at))
                .collect()
        };

    let total_count = i64::try_from(items.len()).unwrap_or(i64::MAX);
    let ctx = course_eval_context(conn, scale, course_id, mode, total_count, &student_ids).await?;
    let students = active_students
        .into_iter()
        .filter_map(|student| {
            let cells: Vec<ProgressCell> = items
                .iter()
                .map(|item| {
                    let completed_at = fact_map.get(&(student.student_id, item.id)).copied();
                    ProgressCell {
                        item_id: item.id,
                        done: completed_at.is_some(),
                        completed_at,
                    }
                })
                .collect();
            let completed_count =
                i64::try_from(cells.iter().filter(|cell| cell.done).count()).unwrap_or(i64::MAX);
            let outcome = ctx.evaluate(student.student_id, completed_count);
            if !matches_status(filter.status, outcome.course_completed, completed_count) {
                return None;
            }
            Some(ProgressStudent {
                student_id: student.student_id,
                name: student.name,
                surname: student.surname,
                completed_count,
                total_count,
                course_completed: outcome.course_completed,
                completed_at: outcome.completed_at,
                current_total: outcome.current_total,
                pass_mark_met: outcome.pass_mark_met,
                items: cells,
            })
        })
        .collect();

    Ok(CourseProgress {
        mode,
        pass_mark: ctx.pass_mark,
        items,
        students,
    })
}

/// Reads one page of active students' progress in `course_id` ordered by `student_id` ascending
/// (ADR-0099). Internal helper for `learning::plugin_read`; the caller has authorized the plugin
/// and confirmed the course exists.
pub async fn student_progress_page(
    conn: &mut PgConnection,
    scale: GradingScale,
    course_id: Uuid,
    after_student_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<StudentProgressSummary>, ProgressError> {
    if limit <= 0 {
        return Ok(Vec::new());
    }
    let student_ids =
        repo::active_student_ids_page(conn, course_id, after_student_id, limit).await?;
    if student_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mode = repo::course_mode(conn, course_id).await?;
    if mode == CompletionMode::Off {
        return Ok(student_ids
            .into_iter()
            .map(|student_id| StudentProgressSummary {
                student_id,
                completed_count: 0,
                total_count: 0,
                course_completed: false,
                completed_at: None,
            })
            .collect());
    }
    let total_count = repo::visible_tracked_item_count(conn, course_id).await?;
    let completed_counts: HashMap<Uuid, i64> =
        repo::student_completed_counts(conn, course_id, Some(&student_ids))
            .await?
            .into_iter()
            .map(|row| (row.student_id, row.completed_count))
            .collect();
    let ctx = course_eval_context(conn, scale, course_id, mode, total_count, &student_ids).await?;
    Ok(student_ids
        .into_iter()
        .map(|student_id| student_progress_summary(&ctx, &completed_counts, student_id))
        .collect())
}

fn student_progress_summary(
    ctx: &CourseEvalContext,
    completed_counts: &HashMap<Uuid, i64>,
    student_id: Uuid,
) -> StudentProgressSummary {
    let completed_count = completed_counts
        .get(&student_id)
        .copied()
        .unwrap_or(0)
        .min(ctx.total_count);
    let outcome = ctx.evaluate(student_id, completed_count);
    StudentProgressSummary {
        student_id,
        completed_count,
        total_count: ctx.total_count,
        course_completed: outcome.course_completed,
        completed_at: outcome.completed_at,
    }
}

/// Synchronously evaluates course completion for one student, emitting `Event::CourseCompleted`
/// at most once when the course is regular and `published` and the user is an active student.
/// Callers that modified `content.facts` hold `content::lock_facts` before calling this.
pub async fn evaluate_student(
    conn: &mut PgConnection,
    scale: GradingScale,
    course_id: Uuid,
    student_id: Uuid,
) -> Result<(), ProgressError> {
    if !repo::is_regular_published_course(conn, course_id).await? {
        return Ok(());
    }
    repo::lock_progress_student(conn, course_id, student_id).await?;
    if !repo::is_regular_published_course(conn, course_id).await?
        || !repo::is_active_student(conn, course_id, student_id).await?
    {
        return Ok(());
    }

    let mode = repo::course_mode(conn, course_id).await?;
    if mode == CompletionMode::Off {
        repo::clear_course_completed(conn, course_id, student_id).await?;
        return Ok(());
    }

    let counts = repo::student_item_counts(conn, course_id, student_id).await?;
    let (pass_mark, totals) = pass_mark_and_totals(conn, scale, course_id, mode).await?;
    let current_total = student_total(pass_mark, &totals, student_id);
    let now_met = is_course_complete(
        mode,
        counts.tracked_count,
        counts.completed_count,
        pass_mark,
        current_total,
    );
    apply_student_completion(conn, course_id, student_id, now_met, true).await
}

/// Re-evaluates all item fact rows and all active students' course completions on a regular
/// `published` course, emitting `ActivityCompleted` and `CourseCompleted` at most once per
/// newly completed unannounced target.
///
/// Must run inside an open transaction: `content::lock_facts` for `FactScope::Course` acquires
/// `LOCK TABLE content.facts IN SHARE ROW EXCLUSIVE MODE`, which PostgreSQL allows only inside
/// a transaction block (matching `learning::rebuild_facts`).
pub async fn recheck_course(
    conn: &mut PgConnection,
    scale: GradingScale,
    course_id: Uuid,
) -> Result<(), ProgressError> {
    if !repo::is_regular_published_course(conn, course_id).await? {
        return Ok(());
    }
    content::lock_facts(conn, &FactScope::Course(course_id)).await?;
    if !repo::is_regular_published_course(conn, course_id).await? {
        return Ok(());
    }

    for pair in repo::course_fact_pairs(conn, course_id).await? {
        content::evaluate_item_completion(conn, pair.item_id, pair.student_id).await?;
    }
    evaluate_course_roster(conn, scale, course_id, true).await
}

/// Recomputes `completed_at` across regular `published`/`archived` courses (or one `course_id`)
/// and silently stamps `completed_announced_at` without emitting any events.
pub async fn rebuild_course(
    conn: &mut PgConnection,
    scale: GradingScale,
    course_id: Option<Uuid>,
) -> Result<(), ProgressError> {
    repo::delete_non_live_course_completions(conn, course_id).await?;
    for cid in repo::rebuildable_course_ids(conn, course_id).await? {
        evaluate_course_roster(conn, scale, cid, false).await?;
    }
    Ok(())
}

/// Copies `completion_mode` from `from_course_id` to `to_course_id` during template creation or
/// course instantiation.
pub async fn copy_settings(
    conn: &mut PgConnection,
    from_course_id: Uuid,
    to_course_id: Uuid,
) -> Result<(), ProgressError> {
    repo::copy_settings(conn, from_course_id, to_course_id).await?;
    Ok(())
}

/// Deletes `progress` rows for a course before course deletion.
pub async fn purge_course(conn: &mut PgConnection, course_id: Uuid) -> Result<(), ProgressError> {
    repo::purge_course(conn, course_id).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
