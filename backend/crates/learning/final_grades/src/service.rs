//! Business rules for course grading periods, suggestions, drafts, publishing, and student reads
//! (ADR-0100). Every user-facing function authorizes first, runs on the caller's connection, and
//! never begins or commits a transaction.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use access::{self, AccessError, Action, Actor, CourseAccess, CourseRole};
use common::{Page, PageParams};
use events::{self, AuditEntry, Event, EventsError};
use gradebook::{self, GradebookError, PeriodSuggestionInputs};
use teaching::{self, TeachingError};
use vumlo_config::{GradingScale, InstitutionMode};

use crate::model::{
    ApplySuggestedResult, ChildPeriodGrade, CreatePeriodInput, ExportFinalGrades, FieldProblem,
    FinalGradeAction, FinalGradeBoard, FinalGradeBoardRow, FinalGradeCell, FinalGradeHistoryEntry,
    FinalGradeInput, MyCourseFinalGrades, MyFinalGradesCourse, Period, PeriodPreset, PeriodSource,
    PeriodTitle, PluginPublishedFinalGrade, PublishedFinalGrade, UpdatePeriodPatch,
};
use crate::repo;
use crate::suggest::{Suggestion, compute_period_suggestion};

#[derive(Debug, thiserror::Error)]
pub enum FinalGradesError {
    #[error(transparent)]
    Forbidden(#[from] AccessError),
    #[error("the request has invalid fields")]
    Invalid(Vec<FieldProblem>),
    #[error("course not found")]
    CourseNotFound,
    #[error("period not found")]
    PeriodNotFound,
    #[error("student not found")]
    StudentNotFound,
    #[error("the student is no longer on the roster")]
    StudentFormer,
    #[error("not a current student of the course")]
    StudentsNotInCourse(Vec<usize>),
    #[error("cannot apply preset when periods already exist")]
    PeriodsAlreadyExist,
    #[error("cannot delete a period that has grades")]
    PeriodHasGrades,
    #[error("cannot delete a period referenced by a rollup period")]
    PeriodIsReferenced,
    #[error("a referenced child period cannot be changed to a rollup period")]
    ReferencedPeriodCannotRollup,
    #[error(transparent)]
    Teaching(TeachingError),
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
) -> Result<CourseAccess, FinalGradesError> {
    teaching::course_access(conn, actor, course_id)
        .await
        .map_err(|error| match error {
            TeachingError::CourseNotFound => FinalGradesError::CourseNotFound,
            other => FinalGradesError::Teaching(other),
        })
}

async fn audit(
    conn: &mut PgConnection,
    actor: &Actor,
    access: CourseAccess,
    action: &'static str,
    course_id: Uuid,
    meta: serde_json::Value,
) -> Result<(), FinalGradesError> {
    events::audit_implicit(
        conn,
        actor,
        access,
        AuditEntry {
            action,
            resource_type: "course",
            resource_id: course_id,
            meta,
        },
    )
    .await?;
    Ok(())
}

fn field_problem(field: &'static str, message: impl Into<String>) -> FieldProblem {
    FieldProblem {
        field,
        message: message.into(),
    }
}

fn has_duplicates(ids: &[Uuid]) -> bool {
    let distinct: HashSet<Uuid> = ids.iter().copied().collect();
    distinct.len() != ids.len()
}

async fn validate_period_scope(
    conn: &mut PgConnection,
    course_id: Uuid,
    self_id: Option<Uuid>,
    source: PeriodSource,
    module_ids: &[Uuid],
    source_period_ids: &[Uuid],
    problems: &mut Vec<FieldProblem>,
) -> Result<(), FinalGradesError> {
    match source {
        PeriodSource::WholeCourse => {
            if !module_ids.is_empty() {
                problems.push(field_problem(
                    "module_ids",
                    "must be empty when source is whole_course",
                ));
            }
            if !source_period_ids.is_empty() {
                problems.push(field_problem(
                    "source_period_ids",
                    "must be empty when source is whole_course",
                ));
            }
        }
        PeriodSource::Modules => {
            if !source_period_ids.is_empty() {
                problems.push(field_problem(
                    "source_period_ids",
                    "must be empty when source is modules",
                ));
            }
            if has_duplicates(module_ids) {
                problems.push(field_problem("module_ids", "must list each module once"));
            } else if !module_ids.is_empty() {
                let expected = i64::try_from(module_ids.len()).unwrap_or(i64::MAX);
                if repo::count_top_modules(conn, course_id, module_ids).await? != expected {
                    problems.push(field_problem(
                        "module_ids",
                        "must be top-level modules of this course",
                    ));
                }
            }
        }
        PeriodSource::Periods => {
            if !module_ids.is_empty() {
                problems.push(field_problem(
                    "module_ids",
                    "must be empty when source is periods",
                ));
            }
            if source_period_ids.is_empty() {
                problems.push(field_problem(
                    "source_period_ids",
                    "rollup periods require at least one source period",
                ));
            } else if has_duplicates(source_period_ids) {
                problems.push(field_problem(
                    "source_period_ids",
                    "must list each source period once",
                ));
            } else if self_id.is_some_and(|id| source_period_ids.contains(&id)) {
                problems.push(field_problem(
                    "source_period_ids",
                    "cannot reference itself",
                ));
            } else {
                let found =
                    repo::period_sources_in_course(conn, course_id, source_period_ids).await?;
                if found.len() != source_period_ids.len() {
                    problems.push(field_problem(
                        "source_period_ids",
                        "must be periods of this course",
                    ));
                } else if found.iter().any(|row| row.source == PeriodSource::Periods) {
                    problems.push(field_problem(
                        "source_period_ids",
                        "cannot reference another rollup period",
                    ));
                }
            }
        }
    }
    Ok(())
}

async fn validate_active_student_list(
    conn: &mut PgConnection,
    course_id: Uuid,
    ids: Vec<Uuid>,
) -> Result<Vec<Uuid>, FinalGradesError> {
    let members: HashSet<Uuid> = repo::student_members_among(conn, course_id, &ids)
        .await?
        .into_iter()
        .collect();
    let outside: Vec<usize> = ids
        .iter()
        .enumerate()
        .filter(|(_, id)| !members.contains(id))
        .map(|(position, _)| position)
        .collect();
    if !outside.is_empty() {
        return Err(FinalGradesError::StudentsNotInCourse(outside));
    }
    let mut deduped = ids;
    deduped.sort_unstable();
    deduped.dedup();
    Ok(deduped)
}

fn suggestion_for_period(
    scale: GradingScale,
    period: &Period,
    student_id: Uuid,
    inputs: &PeriodSuggestionInputs,
    grade_map: &HashMap<(Uuid, Uuid), &repo::GradeRow>,
) -> Suggestion {
    if period.source == PeriodSource::Periods {
        let mut child_published = Vec::with_capacity(period.source_period_ids.len());
        let mut child_drafts = 0u32;
        for &child_id in &period.source_period_ids {
            if let Some(cell) = grade_map.get(&(student_id, child_id)) {
                child_published.push(ChildPeriodGrade {
                    period_id: child_id,
                    score: cell.published_score,
                    status: cell.published_status,
                });
                if cell.has_unpublished_changes {
                    child_drafts += 1;
                }
            }
        }
        compute_period_suggestion(
            scale,
            &period.spec(),
            student_id,
            inputs,
            &child_published,
            child_drafts,
        )
    } else {
        compute_period_suggestion(scale, &period.spec(), student_id, inputs, &[], 0)
    }
}

fn cell_from_row(
    period_id: Uuid,
    row: Option<&repo::GradeRow>,
    suggestion: Suggestion,
) -> FinalGradeCell {
    match row {
        Some(row) => FinalGradeCell {
            period_id,
            draft_score: row.draft_score,
            draft_status: row.draft_status,
            draft_comment: row.draft_comment.clone(),
            published_score: row.published_score,
            published_status: row.published_status,
            published_comment: row.published_comment.clone(),
            published_at: row.published_at,
            has_unpublished_changes: row.has_unpublished_changes,
            suggestion,
        },
        None => FinalGradeCell {
            period_id,
            draft_score: None,
            draft_status: None,
            draft_comment: None,
            published_score: None,
            published_status: None,
            published_comment: None,
            published_at: None,
            has_unpublished_changes: false,
            suggestion,
        },
    }
}

async fn insert_period_with_links(
    conn: &mut PgConnection,
    course_id: Uuid,
    title: &str,
    position: i32,
    source: PeriodSource,
    module_ids: &[Uuid],
    source_period_ids: &[Uuid],
) -> Result<Period, FinalGradesError> {
    let id = Uuid::now_v7();
    repo::insert_period(conn, id, course_id, title, position, source).await?;
    if source == PeriodSource::Modules && !module_ids.is_empty() {
        repo::replace_period_modules(conn, id, module_ids).await?;
    }
    if source == PeriodSource::Periods && !source_period_ids.is_empty() {
        repo::replace_period_sources(conn, id, source_period_ids).await?;
    }
    Ok(Period {
        id,
        title: title.to_owned(),
        position,
        source,
        module_ids: module_ids.to_vec(),
        source_period_ids: source_period_ids.to_vec(),
    })
}

/// Lists grading periods of a course in display order (`position ASC, id ASC`).
pub async fn list_periods(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
) -> Result<Vec<Period>, FinalGradesError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ViewFinalGrades(access))?;
    Ok(repo::list_periods(conn, course_id).await?)
}

/// Creates a grading period in `course_id` (`Action::ManageFinalGrades`).
pub async fn create_period(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
    input: CreatePeriodInput,
) -> Result<Period, FinalGradesError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ManageFinalGrades(access))?;
    repo::lock_course_periods(conn, course_id).await?;

    let mut problems = Vec::new();
    let title = match PeriodTitle::parse(&input.title) {
        Ok(parsed) => parsed.into_string(),
        Err(error) => {
            problems.push(field_problem("title", error.to_string()));
            String::new()
        }
    };
    validate_period_scope(
        conn,
        course_id,
        None,
        input.source,
        &input.module_ids,
        &input.source_period_ids,
        &mut problems,
    )
    .await?;
    if !problems.is_empty() {
        return Err(FinalGradesError::Invalid(problems));
    }

    let position = repo::next_period_position(conn, course_id).await?;
    let period = insert_period_with_links(
        conn,
        course_id,
        &title,
        position,
        input.source,
        &input.module_ids,
        &input.source_period_ids,
    )
    .await?;
    let created = repo::list_periods(conn, course_id)
        .await?
        .into_iter()
        .find(|p| p.id == period.id)
        .unwrap_or(period);

    audit(
        conn,
        actor,
        access,
        "final_grades.period.create",
        course_id,
        json!({ "period_id": created.id, "source": created.source.as_str() }),
    )
    .await?;

    Ok(created)
}

/// Applies a one-click period preset (`school_year` or `single_final`) when 0 periods exist.
pub async fn apply_preset(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
    preset: PeriodPreset,
) -> Result<Vec<Period>, FinalGradesError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ManageFinalGrades(access))?;
    repo::lock_course_periods(conn, course_id).await?;

    if repo::course_has_periods(conn, course_id).await? {
        return Err(FinalGradesError::PeriodsAlreadyExist);
    }

    match preset {
        PeriodPreset::SchoolYear => {
            let sem1 = insert_period_with_links(
                conn,
                course_id,
                "Semester 1",
                0,
                PeriodSource::Modules,
                &[],
                &[],
            )
            .await?;
            let sem2 = insert_period_with_links(
                conn,
                course_id,
                "Semester 2",
                1,
                PeriodSource::Modules,
                &[],
                &[],
            )
            .await?;
            insert_period_with_links(
                conn,
                course_id,
                "Year",
                2,
                PeriodSource::Periods,
                &[],
                &[sem1.id, sem2.id],
            )
            .await?;
        }
        PeriodPreset::SingleFinal => {
            insert_period_with_links(
                conn,
                course_id,
                "Final",
                0,
                PeriodSource::WholeCourse,
                &[],
                &[],
            )
            .await?;
        }
    }

    audit(
        conn,
        actor,
        access,
        "final_grades.period.preset",
        course_id,
        json!({ "preset": preset.as_str() }),
    )
    .await?;

    Ok(repo::list_periods(conn, course_id).await?)
}

/// Updates a grading period's title, source scope, or position (`Action::ManageFinalGrades`).
pub async fn update_period(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
    period_id: Uuid,
    patch: UpdatePeriodPatch,
) -> Result<Period, FinalGradesError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ManageFinalGrades(access))?;
    repo::lock_course_periods(conn, course_id).await?;

    let existing = repo::find_period_for_update(conn, course_id, period_id)
        .await?
        .ok_or(FinalGradesError::PeriodNotFound)?;

    let mut problems = Vec::new();
    let title = match patch.title.as_deref() {
        Some(raw) => match PeriodTitle::parse(raw) {
            Ok(parsed) => parsed.into_string(),
            Err(error) => {
                problems.push(field_problem("title", error.to_string()));
                String::new()
            }
        },
        None => existing.title.clone(),
    };
    let position = match patch.position {
        Some(pos) if pos >= 0 => pos,
        Some(_) => {
            problems.push(field_problem("position", "must be at least 0"));
            existing.position
        }
        None => existing.position,
    };
    if !problems.is_empty() {
        return Err(FinalGradesError::Invalid(problems));
    }

    let new_source = patch.source.unwrap_or(existing.source);
    if existing.source != PeriodSource::Periods
        && new_source == PeriodSource::Periods
        && repo::period_is_referenced(conn, period_id).await?
    {
        return Err(FinalGradesError::ReferencedPeriodCannotRollup);
    }

    let new_module_ids = match patch.module_ids {
        Some(ids) => ids,
        None if new_source == PeriodSource::Modules && existing.source == PeriodSource::Modules => {
            existing.module_ids.clone()
        }
        None => Vec::new(),
    };
    let new_source_period_ids = match patch.source_period_ids {
        Some(ids) => ids,
        None if new_source == PeriodSource::Periods && existing.source == PeriodSource::Periods => {
            existing.source_period_ids.clone()
        }
        None => Vec::new(),
    };

    validate_period_scope(
        conn,
        course_id,
        Some(period_id),
        new_source,
        &new_module_ids,
        &new_source_period_ids,
        &mut problems,
    )
    .await?;
    if !problems.is_empty() {
        return Err(FinalGradesError::Invalid(problems));
    }

    repo::update_period_row(conn, course_id, period_id, &title, position, new_source).await?;
    repo::replace_period_modules(
        conn,
        period_id,
        if new_source == PeriodSource::Modules {
            &new_module_ids
        } else {
            &[]
        },
    )
    .await?;
    repo::replace_period_sources(
        conn,
        period_id,
        if new_source == PeriodSource::Periods {
            &new_source_period_ids
        } else {
            &[]
        },
    )
    .await?;

    let updated = repo::list_periods(conn, course_id)
        .await?
        .into_iter()
        .find(|p| p.id == period_id)
        .ok_or(FinalGradesError::PeriodNotFound)?;

    audit(
        conn,
        actor,
        access,
        "final_grades.period.update",
        course_id,
        json!({ "period_id": period_id, "source": updated.source.as_str() }),
    )
    .await?;

    Ok(updated)
}

/// Reorders all periods of `course_id` (`Action::ManageFinalGrades`).
pub async fn reorder_periods(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
    period_ids: Vec<Uuid>,
) -> Result<Vec<Period>, FinalGradesError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ManageFinalGrades(access))?;
    repo::lock_course_periods(conn, course_id).await?;

    let existing = repo::course_period_ids(conn, course_id).await?;
    let existing_set: HashSet<Uuid> = existing.iter().copied().collect();
    let requested_set: HashSet<Uuid> = period_ids.iter().copied().collect();
    if period_ids.len() != existing.len()
        || requested_set.len() != period_ids.len()
        || requested_set != existing_set
    {
        return Err(FinalGradesError::Invalid(vec![field_problem(
            "period_ids",
            "must list every period of this course once",
        )]));
    }

    if !period_ids.is_empty() {
        repo::reorder_periods(conn, course_id, &period_ids).await?;
    }

    audit(
        conn,
        actor,
        access,
        "final_grades.period.reorder",
        course_id,
        json!({ "period_ids": period_ids }),
    )
    .await?;

    Ok(repo::list_periods(conn, course_id).await?)
}

/// Deletes an empty, unreferenced grading period (`Action::ManageFinalGrades`).
pub async fn delete_period(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
    period_id: Uuid,
) -> Result<(), FinalGradesError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ManageFinalGrades(access))?;
    repo::lock_course_periods(conn, course_id).await?;

    let _period = repo::find_period_for_update(conn, course_id, period_id)
        .await?
        .ok_or(FinalGradesError::PeriodNotFound)?;

    if repo::period_has_grades(conn, period_id).await? {
        return Err(FinalGradesError::PeriodHasGrades);
    }
    if repo::period_is_referenced(conn, period_id).await? {
        return Err(FinalGradesError::PeriodIsReferenced);
    }

    let deleted = repo::delete_period(conn, course_id, period_id)
        .await
        .map_err(|error| match &error {
            sqlx::Error::Database(db) if db.is_foreign_key_violation() => {
                FinalGradesError::PeriodIsReferenced
            }
            _ => FinalGradesError::Db(error),
        })?;
    if deleted == 0 {
        return Err(FinalGradesError::PeriodNotFound);
    }

    audit(
        conn,
        actor,
        access,
        "final_grades.period.delete",
        course_id,
        json!({ "period_id": period_id }),
    )
    .await?;

    Ok(())
}

/// Staff final-grades board (`Action::ViewFinalGrades`), cursor-paginated over active and former
/// students sorted by `surname, name, id`.
pub async fn board(
    conn: &mut PgConnection,
    actor: &Actor,
    scale: GradingScale,
    course_id: Uuid,
    page: PageParams,
) -> Result<FinalGradeBoard, FinalGradesError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ViewFinalGrades(access))?;

    let periods = repo::list_periods(conn, course_id).await?;
    let inputs = gradebook::period_suggestion_inputs(conn, scale, course_id).await?;
    let (target, pass_mark) = match scale {
        GradingScale::Twelve => (None, None),
        GradingScale::Hundred => (Some(inputs.settings.target), inputs.settings.pass_mark),
    };

    let students =
        repo::board_students(conn, course_id, page.after, i64::from(page.limit) + 1).await?;
    let students = Page::from_rows(students, page.limit, |row| row.user_id);

    let period_ids: Vec<Uuid> = periods.iter().map(|p| p.id).collect();
    let student_ids: Vec<Uuid> = students.items.iter().map(|s| s.user_id).collect();
    let grade_rows = repo::grade_rows_for(conn, &period_ids, &student_ids).await?;
    let grade_map: HashMap<(Uuid, Uuid), &repo::GradeRow> = grade_rows
        .iter()
        .map(|row| ((row.student_id, row.period_id), row))
        .collect();

    let rows = students
        .items
        .into_iter()
        .map(|student| {
            let cells = periods
                .iter()
                .map(|period| {
                    let suggestion =
                        suggestion_for_period(scale, period, student.user_id, &inputs, &grade_map);
                    let row = grade_map.get(&(student.user_id, period.id)).copied();
                    cell_from_row(period.id, row, suggestion)
                })
                .collect();
            FinalGradeBoardRow {
                user_id: student.user_id,
                name: student.name,
                surname: student.surname,
                former: student.former,
                cells,
            }
        })
        .collect();

    Ok(FinalGradeBoard {
        periods,
        grading_scale: scale,
        target,
        pass_mark,
        rows,
        next: students.next,
    })
}

/// Saves or clears a draft final grade for an active student (`Action::ManageFinalGrades`).
#[allow(clippy::too_many_arguments)]
pub async fn save_draft(
    conn: &mut PgConnection,
    actor: &Actor,
    scale: GradingScale,
    course_id: Uuid,
    period_id: Uuid,
    student_id: Uuid,
    input: FinalGradeInput,
) -> Result<FinalGradeCell, FinalGradesError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ManageFinalGrades(access))?;

    let period = repo::find_period_shared(conn, course_id, period_id)
        .await?
        .ok_or(FinalGradesError::PeriodNotFound)?;

    if !repo::is_student_member(conn, course_id, student_id).await? {
        return Err(
            if repo::has_final_grades_of_student(conn, course_id, student_id).await? {
                FinalGradesError::StudentFormer
            } else {
                FinalGradesError::StudentNotFound
            },
        );
    }

    let target = gradebook::course_target(conn, scale, course_id).await?;
    let validated = input
        .validate(scale, target)
        .map_err(FinalGradesError::Invalid)?;

    let row = repo::upsert_draft(
        conn,
        period_id,
        student_id,
        validated.score,
        validated.status,
        validated.comment.as_deref(),
    )
    .await?;
    repo::insert_history(
        conn,
        period_id,
        student_id,
        FinalGradeAction::SaveDraft,
        Some(actor.user_id()),
        validated.score,
        validated.status,
        validated.comment.as_deref(),
    )
    .await?;

    audit(
        conn,
        actor,
        access,
        "final_grades.draft.save",
        course_id,
        json!({ "period_id": period_id, "student_id": student_id }),
    )
    .await?;

    let inputs = gradebook::period_suggestion_inputs(conn, scale, course_id).await?;
    let child_rows = if period.source == PeriodSource::Periods {
        repo::grade_rows_for(conn, &period.source_period_ids, &[student_id]).await?
    } else {
        Vec::new()
    };
    let grade_map: HashMap<(Uuid, Uuid), &repo::GradeRow> = child_rows
        .iter()
        .map(|r| ((r.student_id, r.period_id), r))
        .collect();
    let suggestion = suggestion_for_period(scale, &period, student_id, &inputs, &grade_map);

    Ok(cell_from_row(period_id, Some(&row), suggestion))
}

/// Bulk-applies system suggestions into draft cells (`Action::ManageFinalGrades`).
pub async fn apply_suggested(
    conn: &mut PgConnection,
    actor: &Actor,
    scale: GradingScale,
    course_id: Uuid,
    period_id: Uuid,
    student_ids: Option<Vec<Uuid>>,
    overwrite: bool,
) -> Result<ApplySuggestedResult, FinalGradesError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ManageFinalGrades(access))?;

    let period = repo::find_period_shared(conn, course_id, period_id)
        .await?
        .ok_or(FinalGradesError::PeriodNotFound)?;

    let targets = match student_ids {
        Some(ids) => validate_active_student_list(conn, course_id, ids).await?,
        None => repo::active_student_ids(conn, course_id).await?,
    };
    if targets.is_empty() {
        return Ok(ApplySuggestedResult {
            applied_count: 0,
            skipped_count: 0,
        });
    }

    let inputs = gradebook::period_suggestion_inputs(conn, scale, course_id).await?;
    let mut query_periods = vec![period_id];
    if period.source == PeriodSource::Periods {
        query_periods.extend(period.source_period_ids.iter().copied());
    }
    let existing_rows = repo::grade_rows_for(conn, &query_periods, &targets).await?;
    let grade_map: HashMap<(Uuid, Uuid), &repo::GradeRow> = existing_rows
        .iter()
        .map(|r| ((r.student_id, r.period_id), r))
        .collect();

    let mut applied_count = 0u32;
    let mut skipped_count = 0u32;

    for student_id in targets {
        let suggestion = suggestion_for_period(scale, &period, student_id, &inputs, &grade_map);
        let Some(suggested) = suggestion.suggested_score else {
            skipped_count += 1;
            continue;
        };
        let existing_empty = grade_map
            .get(&(student_id, period_id))
            .is_none_or(|row| row.draft_score.is_none() && row.draft_status.is_none());
        if !overwrite && !existing_empty {
            skipped_count += 1;
            continue;
        }
        let comment = repo::upsert_suggested_draft(conn, period_id, student_id, suggested).await?;
        repo::insert_history(
            conn,
            period_id,
            student_id,
            FinalGradeAction::ApplySuggested,
            Some(actor.user_id()),
            Some(suggested),
            None,
            comment.as_deref(),
        )
        .await?;
        applied_count += 1;
    }

    if applied_count > 0 {
        audit(
            conn,
            actor,
            access,
            "final_grades.apply_suggested",
            course_id,
            json!({
                "period_id": period_id,
                "applied_count": applied_count,
                "skipped_count": skipped_count,
            }),
        )
        .await?;
    }

    Ok(ApplySuggestedResult {
        applied_count,
        skipped_count,
    })
}

/// Publishes changed drafts of active students (`Action::ManageFinalGrades`), emitting
/// `Event::FinalGradePublished` only when the published value becomes non-empty.
pub async fn publish_final_grades(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
    period_id: Uuid,
    student_ids: Option<Vec<Uuid>>,
) -> Result<Vec<Uuid>, FinalGradesError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ManageFinalGrades(access))?;

    let _period = repo::find_period_shared(conn, course_id, period_id)
        .await?
        .ok_or(FinalGradesError::PeriodNotFound)?;

    let only = match student_ids {
        Some(ids) => Some(validate_active_student_list(conn, course_id, ids).await?),
        None => None,
    };

    let locked = repo::lock_publishable(conn, period_id, course_id, only.as_deref()).await?;
    if locked.is_empty() {
        return Ok(Vec::new());
    }

    let published = repo::publish_rows(conn, period_id, &locked).await?;
    for row in &published {
        repo::insert_history(
            conn,
            period_id,
            row.student_id,
            FinalGradeAction::Publish,
            Some(actor.user_id()),
            row.score,
            row.status,
            row.comment.as_deref(),
        )
        .await?;
        if row.score.is_some() || row.status.is_some() || row.comment.is_some() {
            events::emit(
                conn,
                Event::FinalGradePublished {
                    course_id,
                    period_id,
                    student_id: row.student_id,
                },
            )
            .await?;
        }
    }

    let ids: Vec<Uuid> = published.iter().map(|row| row.student_id).collect();
    if !ids.is_empty() {
        audit(
            conn,
            actor,
            access,
            "final_grades.publish",
            course_id,
            json!({ "period_id": period_id, "student_ids": ids }),
        )
        .await?;
    }

    Ok(ids)
}

/// Recorded final-grade changes for one `(period, student)` pair, newest first (`Action::ViewFinalGrades`).
pub async fn grade_history(
    conn: &mut PgConnection,
    actor: &Actor,
    course_id: Uuid,
    period_id: Uuid,
    student_id: Uuid,
    page: PageParams,
) -> Result<Page<FinalGradeHistoryEntry>, FinalGradesError> {
    let access = course_access(conn, actor, course_id).await?;
    access::authorize(actor, Action::ViewFinalGrades(access))?;

    if !repo::period_exists_in_course(conn, course_id, period_id).await? {
        return Err(FinalGradesError::PeriodNotFound);
    }

    let rows = repo::list_history(
        conn,
        period_id,
        student_id,
        page.after,
        i64::from(page.limit) + 1,
    )
    .await?;
    Ok(Page::from_rows(rows, page.limit, |entry| entry.id))
}

/// Caller's published final grades in one course (`Action::ViewOwnFinalGrades` or
/// `Action::ViewFormerFinalGrades`). Never selects `draft_*` columns.
pub async fn my_final_grades(
    conn: &mut PgConnection,
    actor: &Actor,
    scale: GradingScale,
    course_id: Uuid,
) -> Result<MyCourseFinalGrades, FinalGradesError> {
    let access = match course_access(conn, actor, course_id).await {
        Ok(access) => Some(access),
        Err(FinalGradesError::CourseNotFound) => None,
        Err(other) => return Err(other),
    };

    if let Some(access) = access
        && access::authorize(actor, Action::ViewOwnFinalGrades(access)).is_ok()
    {
        let periods = repo::my_published_periods(conn, course_id, actor.user_id()).await?;
        let target = gradebook::course_target(conn, scale, course_id).await?;
        return Ok(MyCourseFinalGrades {
            course_id,
            grading_scale: scale,
            target,
            periods,
        });
    }

    let has_rows = repo::has_published_final_grades(conn, course_id, actor.user_id()).await?;
    if !has_rows {
        return Err(match access {
            Some(_) => FinalGradesError::Forbidden(AccessError::Denied),
            None => FinalGradesError::CourseNotFound,
        });
    }
    access::authorize(actor, Action::ViewFormerFinalGrades { has_rows })?;

    let periods = repo::my_published_periods(conn, course_id, actor.user_id()).await?;
    let target = gradebook::course_target(conn, scale, course_id).await?;
    Ok(MyCourseFinalGrades {
        course_id,
        grading_scale: scale,
        target,
        periods,
    })
}

/// Caller's published final grades across all open and former courses (`/me/final-grades`).
/// Never selects `draft_*` columns.
pub async fn me_final_grades(
    conn: &mut PgConnection,
    actor: &Actor,
    scale: GradingScale,
) -> Result<Vec<MyFinalGradesCourse>, FinalGradesError> {
    access::authorize(actor, Action::ViewOwnCourses)?;
    let rows = repo::me_published_rows(conn, actor.user_id()).await?;
    let mut courses: Vec<MyFinalGradesCourse> = Vec::new();
    let mut index_by_course: HashMap<Uuid, usize> = HashMap::new();

    for row in rows {
        let allowed = if row.former {
            access::authorize(actor, Action::ViewFormerFinalGrades { has_rows: true }).is_ok()
        } else {
            let access = CourseAccess {
                role: Some(CourseRole::Student),
                is_owner: false,
                status: row.course_status,
                unit_grant: None,
            };
            access::authorize(actor, Action::ViewOwnFinalGrades(access)).is_ok()
        };
        if !allowed {
            continue;
        }

        if let Some(&idx) = index_by_course.get(&row.course_id) {
            courses[idx].periods.push(row.period);
        } else {
            let target = gradebook::course_target(conn, scale, row.course_id).await?;
            let idx = courses.len();
            index_by_course.insert(row.course_id, idx);
            courses.push(MyFinalGradesCourse {
                course_id: row.course_id,
                course_title: row.course_title,
                course_code: row.course_code,
                term_name: row.term_name,
                former: row.former,
                grading_scale: scale,
                target,
                periods: vec![row.period],
            });
        }
    }

    Ok(courses)
}

// ---------------------------------------------------------------------------------------------
// Internal / flow helpers for `learning` (Stage 2/3); the caller has authorized the course.
// ---------------------------------------------------------------------------------------------

/// Inserts a default `"Final"` (`whole_course`, `position = 0`) period when `mode` is
/// `InstitutionMode::University` and the course has 0 periods.
pub async fn init_default_period(
    conn: &mut PgConnection,
    mode: InstitutionMode,
    course_id: Uuid,
) -> Result<(), FinalGradesError> {
    if mode != InstitutionMode::University {
        return Ok(());
    }
    repo::lock_course_periods(conn, course_id).await?;
    if !repo::course_has_periods(conn, course_id).await? {
        repo::insert_period(
            conn,
            Uuid::now_v7(),
            course_id,
            "Final",
            0,
            PeriodSource::WholeCourse,
        )
        .await?;
    }
    Ok(())
}

/// Copies grading periods from `from_course_id` to `to_course_id`, remapping `period_id`,
/// `period_modules.module_id` via `module_map`, and `period_sources.source_period_id`.
pub async fn copy_periods(
    conn: &mut PgConnection,
    from_course_id: Uuid,
    to_course_id: Uuid,
    module_map: &[(Uuid, Uuid)],
) -> Result<(), FinalGradesError> {
    repo::copy_periods(conn, from_course_id, to_course_id, module_map).await?;
    Ok(())
}

/// Locks every period row of `course_id` `FOR UPDATE`, for course deletion (ADR-0100): an
/// in-flight final-grade write (`save_draft`, `apply_suggested`, `publish_final_grades`) holds
/// `FOR SHARE` on a period row, so locking the periods before `has_final_grades_in_course` ensures
/// any committed final grade is seen. Does not take the period advisory lock because callers
/// already hold `FOR UPDATE` on `teaching.courses` (taking the advisory lock afterwards would
/// invert lock order with `create_period` / `apply_preset`).
pub async fn lock_course_periods(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<(), FinalGradesError> {
    repo::lock_periods_of_course(conn, course_id).await?;
    Ok(())
}

/// True when any period of `course_id` has a non-empty draft or published final grade.
pub async fn has_final_grades_in_course(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<bool, FinalGradesError> {
    Ok(repo::has_final_grades_in_course(conn, course_id).await?)
}

/// Deletes `final_grades` rows for `course_id` before course deletion; refuses with
/// `PeriodHasGrades` if any non-empty grade exists.
pub async fn purge_course(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<u64, FinalGradesError> {
    if repo::has_final_grades_in_course(conn, course_id).await? {
        return Err(FinalGradesError::PeriodHasGrades);
    }
    Ok(repo::purge_course(conn, course_id).await?)
}

/// Periods and published non-empty final grades for Stage 2's XLSX export (never selects `draft_*`).
pub async fn published_for_export(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<ExportFinalGrades, FinalGradesError> {
    let periods = repo::list_periods(conn, course_id).await?;
    let rows = repo::published_grades_for_export(conn, course_id).await?;
    let mut grades: HashMap<(Uuid, Uuid), PublishedFinalGrade> = HashMap::with_capacity(rows.len());
    for row in rows {
        grades.insert((row.student_id, row.period_id), row.value);
    }
    Ok(ExportFinalGrades { periods, grades })
}

/// One page of published non-empty final grades of `course_id` ordered by
/// `(published_at ASC, period_id ASC, student_id ASC)` for `learning::plugin_read` (ADR-0100).
/// Never selects `draft_*` columns; the caller has already authorized the plugin and confirmed
/// the course exists.
pub async fn published_for_plugin(
    conn: &mut PgConnection,
    course_id: Uuid,
    updated_since: Option<DateTime<Utc>>,
    after: Option<(DateTime<Utc>, Uuid, Uuid)>,
    limit: i64,
) -> Result<Vec<PluginPublishedFinalGrade>, FinalGradesError> {
    if limit <= 0 {
        return Ok(Vec::new());
    }
    Ok(repo::published_for_plugin(conn, course_id, updated_since, after, limit).await?)
}

#[cfg(test)]
mod tests;
