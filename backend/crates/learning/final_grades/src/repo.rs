//! SQL only for `final_grades`. Reads lower layers strictly through declared views and writes only
//! `final_grades.*`. Student-facing and export reads select from `final_grades.published_final_grades`
//! (`published_*` only, never `draft_*`).

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use sqlx::types::Decimal;
use uuid::Uuid;

use access::CourseStatus;

use crate::model::{
    FinalGradeAction, FinalGradeHistoryEntry, FinalStatus, HistoryActor, Period, PeriodSource,
    PluginPublishedFinalGrade, PublishedFinalGrade, StudentPeriodFinalGrade,
};

pub async fn lock_course_periods(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('final_grades_periods:' || $1::text, 0))",
        course_id.to_string()
    )
    .execute(conn)
    .await?;
    Ok(())
}

struct PeriodRow {
    id: Uuid,
    title: String,
    position: i32,
    source: PeriodSource,
}

async fn attach_period_links(
    conn: &mut PgConnection,
    rows: Vec<PeriodRow>,
) -> Result<Vec<Period>, sqlx::Error> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let period_ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let module_rows = sqlx::query!(
        r#"SELECT pm.period_id, pm.module_id
           FROM final_grades.period_modules pm
           JOIN content.module_list m ON m.id = pm.module_id
           WHERE pm.period_id = ANY($1)
           ORDER BY m.position ASC, pm.module_id ASC"#,
        &period_ids
    )
    .fetch_all(&mut *conn)
    .await?;

    let source_rows = sqlx::query!(
        r#"SELECT ps.period_id, ps.source_period_id
           FROM final_grades.period_sources ps
           JOIN final_grades.periods sp ON sp.id = ps.source_period_id
           WHERE ps.period_id = ANY($1)
           ORDER BY sp.position ASC, ps.source_period_id ASC"#,
        &period_ids
    )
    .fetch_all(conn)
    .await?;

    let mut modules_by_period: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for row in module_rows {
        modules_by_period
            .entry(row.period_id)
            .or_default()
            .push(row.module_id);
    }

    let mut sources_by_period: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for row in source_rows {
        sources_by_period
            .entry(row.period_id)
            .or_default()
            .push(row.source_period_id);
    }

    Ok(rows
        .into_iter()
        .map(|row| Period {
            module_ids: modules_by_period.remove(&row.id).unwrap_or_default(),
            source_period_ids: sources_by_period.remove(&row.id).unwrap_or_default(),
            id: row.id,
            title: row.title,
            position: row.position,
            source: row.source,
        })
        .collect())
}

pub async fn list_periods(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<Vec<Period>, sqlx::Error> {
    let rows = sqlx::query_as!(
        PeriodRow,
        r#"SELECT id, title, position, source AS "source: PeriodSource"
           FROM final_grades.periods
           WHERE course_id = $1
           ORDER BY position ASC, id ASC"#,
        course_id
    )
    .fetch_all(&mut *conn)
    .await?;
    attach_period_links(conn, rows).await
}

pub async fn find_period_for_update(
    conn: &mut PgConnection,
    course_id: Uuid,
    period_id: Uuid,
) -> Result<Option<Period>, sqlx::Error> {
    let row = sqlx::query_as!(
        PeriodRow,
        r#"SELECT id, title, position, source AS "source: PeriodSource"
           FROM final_grades.periods
           WHERE id = $1 AND course_id = $2
           FOR UPDATE"#,
        period_id,
        course_id
    )
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(attach_period_links(conn, vec![row])
        .await?
        .into_iter()
        .next())
}

pub async fn find_period_shared(
    conn: &mut PgConnection,
    course_id: Uuid,
    period_id: Uuid,
) -> Result<Option<Period>, sqlx::Error> {
    let row = sqlx::query_as!(
        PeriodRow,
        r#"SELECT id, title, position, source AS "source: PeriodSource"
           FROM final_grades.periods
           WHERE id = $1 AND course_id = $2
           FOR SHARE"#,
        period_id,
        course_id
    )
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(attach_period_links(conn, vec![row])
        .await?
        .into_iter()
        .next())
}

pub async fn period_exists_in_course(
    conn: &mut PgConnection,
    course_id: Uuid,
    period_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM final_grades.periods WHERE id = $1 AND course_id = $2
           ) AS "exists!""#,
        period_id,
        course_id
    )
    .fetch_one(conn)
    .await
}

pub async fn course_has_periods(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM final_grades.periods WHERE course_id = $1
           ) AS "has!""#,
        course_id
    )
    .fetch_one(conn)
    .await
}

pub async fn next_period_position(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT COALESCE(max(position), -1) + 1 AS "next!"
           FROM final_grades.periods
           WHERE course_id = $1"#,
        course_id
    )
    .fetch_one(conn)
    .await
}

pub async fn insert_period(
    conn: &mut PgConnection,
    id: Uuid,
    course_id: Uuid,
    title: &str,
    position: i32,
    source: PeriodSource,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO final_grades.periods (id, course_id, title, position, source)
         VALUES ($1, $2, $3, $4, $5)",
        id,
        course_id,
        title,
        position,
        source.as_str()
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn update_period_row(
    conn: &mut PgConnection,
    course_id: Uuid,
    period_id: Uuid,
    title: &str,
    position: i32,
    source: PeriodSource,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE final_grades.periods
         SET title = $3, position = $4, source = $5, updated_at = now()
         WHERE id = $1 AND course_id = $2",
        period_id,
        course_id,
        title,
        position,
        source.as_str()
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn replace_period_modules(
    conn: &mut PgConnection,
    period_id: Uuid,
    module_ids: &[Uuid],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM final_grades.period_modules WHERE period_id = $1",
        period_id
    )
    .execute(&mut *conn)
    .await?;
    if !module_ids.is_empty() {
        sqlx::query!(
            "INSERT INTO final_grades.period_modules (period_id, module_id)
             SELECT $1, id FROM unnest($2::uuid[]) AS id",
            period_id,
            module_ids
        )
        .execute(conn)
        .await?;
    }
    Ok(())
}

pub async fn replace_period_sources(
    conn: &mut PgConnection,
    period_id: Uuid,
    source_period_ids: &[Uuid],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM final_grades.period_sources WHERE period_id = $1",
        period_id
    )
    .execute(&mut *conn)
    .await?;
    if !source_period_ids.is_empty() {
        sqlx::query!(
            "INSERT INTO final_grades.period_sources (period_id, source_period_id)
             SELECT $1, id FROM unnest($2::uuid[]) AS id",
            period_id,
            source_period_ids
        )
        .execute(conn)
        .await?;
    }
    Ok(())
}

pub async fn course_period_ids(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM final_grades.periods WHERE course_id = $1 ORDER BY position ASC, id ASC",
        course_id
    )
    .fetch_all(conn)
    .await
}

pub async fn reorder_periods(
    conn: &mut PgConnection,
    course_id: Uuid,
    period_ids: &[Uuid],
) -> Result<(), sqlx::Error> {
    let positions: Vec<i32> = (0..period_ids.len())
        .map(|i| i32::try_from(i).unwrap_or(i32::MAX))
        .collect();
    sqlx::query!(
        "UPDATE final_grades.periods p
         SET position = v.pos, updated_at = now()
         FROM unnest($2::uuid[], $3::integer[]) AS v(id, pos)
         WHERE p.id = v.id AND p.course_id = $1",
        course_id,
        period_ids,
        &positions
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn count_top_modules(
    conn: &mut PgConnection,
    course_id: Uuid,
    module_ids: &[Uuid],
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "count!"
           FROM content.module_list
           WHERE course_id = $1 AND parent_id IS NULL AND id = ANY($2)"#,
        course_id,
        module_ids
    )
    .fetch_one(conn)
    .await
}

pub struct PeriodSourceKind {
    pub source: PeriodSource,
}

pub async fn period_sources_in_course(
    conn: &mut PgConnection,
    course_id: Uuid,
    ids: &[Uuid],
) -> Result<Vec<PeriodSourceKind>, sqlx::Error> {
    sqlx::query_as!(
        PeriodSourceKind,
        r#"SELECT source AS "source: PeriodSource"
           FROM final_grades.periods
           WHERE course_id = $1 AND id = ANY($2)"#,
        course_id,
        ids
    )
    .fetch_all(conn)
    .await
}

pub async fn period_is_referenced(
    conn: &mut PgConnection,
    period_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM final_grades.period_sources WHERE source_period_id = $1
           ) AS "referenced!""#,
        period_id
    )
    .fetch_one(conn)
    .await
}

pub async fn period_has_grades(
    conn: &mut PgConnection,
    period_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM final_grades.grades
               WHERE period_id = $1
                 AND (draft_score IS NOT NULL OR draft_status IS NOT NULL OR draft_comment IS NOT NULL
                      OR published_score IS NOT NULL OR published_status IS NOT NULL
                      OR published_comment IS NOT NULL)
           ) AS "has!""#,
        period_id
    )
    .fetch_one(conn)
    .await
}

pub async fn delete_period(
    conn: &mut PgConnection,
    course_id: Uuid,
    period_id: Uuid,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "DELETE FROM final_grades.periods WHERE id = $1 AND course_id = $2",
        period_id,
        course_id
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

pub async fn is_student_member(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM teaching.effective_members
               WHERE course_id = $1 AND user_id = $2 AND class = 'learner'
           ) AS "member!""#,
        course_id,
        student_id
    )
    .fetch_one(conn)
    .await
}

pub async fn student_members_among(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_ids: &[Uuid],
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT user_id AS "user_id!"
           FROM teaching.effective_members
           WHERE course_id = $1 AND class = 'learner' AND user_id = ANY($2)"#,
        course_id,
        student_ids
    )
    .fetch_all(conn)
    .await
}

pub async fn active_student_ids(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT user_id AS "user_id!"
           FROM teaching.effective_members
           WHERE course_id = $1 AND class = 'learner'
           ORDER BY user_id"#,
        course_id
    )
    .fetch_all(conn)
    .await
}

pub async fn has_final_grades_of_student(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM final_grades.grades g
               JOIN final_grades.periods p ON p.id = g.period_id
               WHERE p.course_id = $1 AND g.student_id = $2
                 AND (g.draft_score IS NOT NULL OR g.draft_status IS NOT NULL
                      OR g.draft_comment IS NOT NULL OR g.published_score IS NOT NULL
                      OR g.published_status IS NOT NULL OR g.published_comment IS NOT NULL)
           ) AS "has!""#,
        course_id,
        student_id
    )
    .fetch_one(conn)
    .await
}

pub async fn has_published_final_grades(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM final_grades.published_final_grades g
               JOIN final_grades.periods p ON p.id = g.period_id
               JOIN teaching.course_list c ON c.id = p.course_id
               WHERE p.course_id = $1 AND g.student_id = $2
                 AND c.kind = 'regular'
                 AND c.status IN ('published', 'archived')
                 AND (g.published_score IS NOT NULL
                      OR g.published_status IS NOT NULL
                      OR g.published_comment IS NOT NULL)
           ) AS "has!""#,
        course_id,
        student_id
    )
    .fetch_one(conn)
    .await
}

pub struct BoardStudentRow {
    pub user_id: Uuid,
    pub name: String,
    pub surname: String,
    pub former: bool,
}

pub async fn board_students(
    conn: &mut PgConnection,
    course_id: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<BoardStudentRow>, sqlx::Error> {
    sqlx::query_as!(
        BoardStudentRow,
        r#"WITH candidates AS (
               SELECT user_id AS "id" FROM teaching.effective_members
               WHERE course_id = $1 AND class = 'learner'
             UNION
               SELECT g.student_id FROM final_grades.grades g
               JOIN final_grades.periods p ON p.id = g.period_id
               WHERE p.course_id = $1
                 AND (g.draft_score IS NOT NULL OR g.draft_status IS NOT NULL
                      OR g.draft_comment IS NOT NULL OR g.published_score IS NOT NULL
                      OR g.published_status IS NOT NULL OR g.published_comment IS NOT NULL)
           )
           SELECT u.id AS "user_id!", u.name AS "name!", u.surname AS "surname!",
                  NOT EXISTS (
                      SELECT 1 FROM teaching.effective_members m
                      WHERE m.course_id = $1 AND m.user_id = u.id AND m.class = 'learner'
                  ) AS "former!"
           FROM candidates c
           JOIN auth.people u ON u.id = c.id
           WHERE ($2::uuid IS NULL
                  OR (u.surname, u.name, u.id) > (SELECT x.surname, x.name, x.id
                                                  FROM auth.people x WHERE x.id = $2))
           ORDER BY u.surname, u.name, u.id
           LIMIT $3"#,
        course_id,
        after,
        limit
    )
    .fetch_all(conn)
    .await
}

#[derive(Debug, Clone)]
pub struct GradeRow {
    pub period_id: Uuid,
    pub student_id: Uuid,
    pub draft_score: Option<Decimal>,
    pub draft_status: Option<FinalStatus>,
    pub draft_comment: Option<String>,
    pub published_score: Option<Decimal>,
    pub published_status: Option<FinalStatus>,
    pub published_comment: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub has_unpublished_changes: bool,
}

pub async fn grade_rows_for(
    conn: &mut PgConnection,
    period_ids: &[Uuid],
    student_ids: &[Uuid],
) -> Result<Vec<GradeRow>, sqlx::Error> {
    if period_ids.is_empty() || student_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as!(
        GradeRow,
        r#"SELECT period_id, student_id,
                  draft_score, draft_status AS "draft_status?: FinalStatus", draft_comment,
                  published_score, published_status AS "published_status?: FinalStatus",
                  published_comment, published_at,
                  ROW(draft_score, draft_status, draft_comment)
                      IS DISTINCT FROM ROW(published_score, published_status, published_comment)
                      AS "has_unpublished_changes!"
           FROM final_grades.grades
           WHERE period_id = ANY($1) AND student_id = ANY($2)"#,
        period_ids,
        student_ids
    )
    .fetch_all(conn)
    .await
}

pub async fn upsert_draft(
    conn: &mut PgConnection,
    period_id: Uuid,
    student_id: Uuid,
    score: Option<Decimal>,
    status: Option<FinalStatus>,
    comment: Option<&str>,
) -> Result<GradeRow, sqlx::Error> {
    sqlx::query_as!(
        GradeRow,
        r#"INSERT INTO final_grades.grades
               (period_id, student_id, draft_score, draft_status, draft_comment)
           VALUES ($1, $2, $3, $4, $5)
           ON CONFLICT (period_id, student_id) DO UPDATE
           SET draft_score = EXCLUDED.draft_score,
               draft_status = EXCLUDED.draft_status,
               draft_comment = EXCLUDED.draft_comment,
               updated_at = now()
           RETURNING period_id, student_id,
                     draft_score, draft_status AS "draft_status?: FinalStatus", draft_comment,
                     published_score, published_status AS "published_status?: FinalStatus",
                     published_comment, published_at,
                     ROW(draft_score, draft_status, draft_comment)
                         IS DISTINCT FROM ROW(published_score, published_status, published_comment)
                         AS "has_unpublished_changes!""#,
        period_id,
        student_id,
        score,
        status.map(FinalStatus::as_str),
        comment
    )
    .fetch_one(conn)
    .await
}

pub async fn upsert_suggested_draft(
    conn: &mut PgConnection,
    period_id: Uuid,
    student_id: Uuid,
    score: Decimal,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO final_grades.grades
             (period_id, student_id, draft_score, draft_status)
         VALUES ($1, $2, $3, NULL)
         ON CONFLICT (period_id, student_id) DO UPDATE
         SET draft_score = EXCLUDED.draft_score,
             draft_status = NULL,
             updated_at = now()
         RETURNING draft_comment",
        period_id,
        student_id,
        score
    )
    .fetch_one(conn)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_history(
    conn: &mut PgConnection,
    period_id: Uuid,
    student_id: Uuid,
    action: FinalGradeAction,
    actor_id: Option<Uuid>,
    score: Option<Decimal>,
    status: Option<FinalStatus>,
    comment: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO final_grades.grade_history
             (id, period_id, student_id, action, score, status, comment, actor_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        Uuid::now_v7(),
        period_id,
        student_id,
        action.as_str(),
        score,
        status.map(FinalStatus::as_str),
        comment,
        actor_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn lock_publishable(
    conn: &mut PgConnection,
    period_id: Uuid,
    course_id: Uuid,
    only: Option<&[Uuid]>,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT g.student_id
           FROM final_grades.grades g
           JOIN teaching.effective_members m
             ON m.course_id = $2 AND m.user_id = g.student_id AND m.class = 'learner'
           WHERE g.period_id = $1
             AND ($3::uuid[] IS NULL OR g.student_id = ANY($3))
             AND ROW(g.draft_score, g.draft_status, g.draft_comment)
                 IS DISTINCT FROM ROW(g.published_score, g.published_status, g.published_comment)
           ORDER BY g.student_id
           FOR UPDATE OF g"#,
        period_id,
        course_id,
        only
    )
    .fetch_all(conn)
    .await
}

pub struct PublishedRow {
    pub student_id: Uuid,
    pub score: Option<Decimal>,
    pub status: Option<FinalStatus>,
    pub comment: Option<String>,
}

pub async fn publish_rows(
    conn: &mut PgConnection,
    period_id: Uuid,
    student_ids: &[Uuid],
) -> Result<Vec<PublishedRow>, sqlx::Error> {
    sqlx::query_as!(
        PublishedRow,
        r#"UPDATE final_grades.grades
           SET published_score = draft_score,
               published_status = draft_status,
               published_comment = draft_comment,
               published_at = CASE
                   WHEN draft_score IS NOT NULL OR draft_status IS NOT NULL
                        OR draft_comment IS NOT NULL
                   THEN now()
                   ELSE NULL
               END,
               updated_at = now()
           WHERE period_id = $1
             AND student_id = ANY($2)
             AND ROW(draft_score, draft_status, draft_comment)
                 IS DISTINCT FROM ROW(published_score, published_status, published_comment)
           RETURNING student_id,
                     published_score AS score,
                     published_status AS "status?: FinalStatus",
                     published_comment AS comment"#,
        period_id,
        student_ids
    )
    .fetch_all(conn)
    .await
}

pub async fn list_history(
    conn: &mut PgConnection,
    period_id: Uuid,
    student_id: Uuid,
    before: Option<Uuid>,
    limit: i64,
) -> Result<Vec<FinalGradeHistoryEntry>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT h.id, h.action AS "action: FinalGradeAction", h.score,
                  h.status AS "status?: FinalStatus", h.comment, h.at,
                  h.actor_id AS "actor_id?", u.name AS "actor_name?",
                  u.surname AS "actor_surname?"
           FROM final_grades.grade_history h
           LEFT JOIN auth.people u ON u.id = h.actor_id
           WHERE h.period_id = $1 AND h.student_id = $2 AND ($3::uuid IS NULL OR h.id < $3)
           ORDER BY h.id DESC
           LIMIT $4"#,
        period_id,
        student_id,
        before,
        limit
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| FinalGradeHistoryEntry {
            id: row.id,
            action: row.action,
            score: row.score,
            status: row.status,
            comment: row.comment,
            actor: row.actor_id.zip(row.actor_name).zip(row.actor_surname).map(
                |((user_id, name), surname)| HistoryActor {
                    user_id,
                    name,
                    surname,
                },
            ),
            at: row.at,
        })
        .collect())
}

pub async fn my_published_periods(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_id: Uuid,
) -> Result<Vec<StudentPeriodFinalGrade>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT p.id AS "period_id!",
                  p.title AS "period_title!",
                  p.position AS "position!",
                  p.source AS "source!: PeriodSource",
                  g.published_score,
                  g.published_status AS "published_status?: FinalStatus",
                  g.published_comment,
                  g.published_at AS "published_at!"
           FROM final_grades.published_final_grades g
           JOIN final_grades.periods p ON p.id = g.period_id
           JOIN teaching.course_list c ON c.id = p.course_id
           WHERE p.course_id = $1
             AND g.student_id = $2
             AND c.kind = 'regular'
             AND c.status IN ('published', 'archived')
             AND g.published_at IS NOT NULL
             AND (g.published_score IS NOT NULL
                  OR g.published_status IS NOT NULL
                  OR g.published_comment IS NOT NULL)
           ORDER BY p.position ASC, p.id ASC"#,
        course_id,
        student_id
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| StudentPeriodFinalGrade {
            period_id: row.period_id,
            period_title: row.period_title,
            position: row.position,
            source: row.source,
            score: row.published_score,
            status: row.published_status,
            comment: row.published_comment,
            published_at: row.published_at,
        })
        .collect())
}

pub struct MePublishedRow {
    pub course_id: Uuid,
    pub course_title: String,
    pub course_code: String,
    pub course_status: CourseStatus,
    pub term_name: Option<String>,
    pub former: bool,
    pub period: StudentPeriodFinalGrade,
}

pub async fn me_published_rows(
    conn: &mut PgConnection,
    student_id: Uuid,
) -> Result<Vec<MePublishedRow>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT c.id AS "course_id!",
                  c.title AS "course_title!",
                  c.code AS "course_code!",
                  c.status AS "course_status!: CourseStatus",
                  t.name AS "term_name?",
                  NOT EXISTS (
                      SELECT 1 FROM teaching.effective_members m
                      WHERE m.course_id = c.id AND m.user_id = $1 AND m.class = 'learner'
                  ) AS "former!",
                  p.id AS "period_id!",
                  p.title AS "period_title!",
                  p.position AS "position!",
                  p.source AS "source!: PeriodSource",
                  g.published_score,
                  g.published_status AS "published_status?: FinalStatus",
                  g.published_comment,
                  g.published_at AS "published_at!"
           FROM final_grades.published_final_grades g
           JOIN final_grades.periods p ON p.id = g.period_id
           JOIN teaching.course_list c ON c.id = p.course_id
           LEFT JOIN org.term_list t ON t.id = c.term_id
           WHERE g.student_id = $1
             AND c.kind = 'regular'
             AND c.status IN ('published', 'archived')
             AND g.published_at IS NOT NULL
             AND (g.published_score IS NOT NULL
                  OR g.published_status IS NOT NULL
                  OR g.published_comment IS NOT NULL)
           ORDER BY c.title ASC, c.id ASC, p.position ASC, p.id ASC"#,
        student_id
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| MePublishedRow {
            course_id: row.course_id,
            course_title: row.course_title,
            course_code: row.course_code,
            course_status: row.course_status,
            term_name: row.term_name,
            former: row.former,
            period: StudentPeriodFinalGrade {
                period_id: row.period_id,
                period_title: row.period_title,
                position: row.position,
                source: row.source,
                score: row.published_score,
                status: row.published_status,
                comment: row.published_comment,
                published_at: row.published_at,
            },
        })
        .collect())
}

pub async fn copy_periods(
    conn: &mut PgConnection,
    from_course_id: Uuid,
    to_course_id: Uuid,
    module_map: &[(Uuid, Uuid)],
) -> Result<(), sqlx::Error> {
    let source_periods = list_periods(&mut *conn, from_course_id).await?;
    if source_periods.is_empty() {
        return Ok(());
    }
    let period_map: HashMap<Uuid, Uuid> = source_periods
        .iter()
        .map(|p| (p.id, Uuid::now_v7()))
        .collect();
    let mod_map: HashMap<Uuid, Uuid> = module_map.iter().copied().collect();

    let mut new_ids = Vec::with_capacity(source_periods.len());
    let mut titles = Vec::with_capacity(source_periods.len());
    let mut positions = Vec::with_capacity(source_periods.len());
    let mut sources = Vec::with_capacity(source_periods.len());
    let mut pm_period_ids = Vec::new();
    let mut pm_module_ids = Vec::new();
    let mut ps_period_ids = Vec::new();
    let mut ps_source_ids = Vec::new();

    for period in &source_periods {
        let new_id = period_map[&period.id];
        new_ids.push(new_id);
        titles.push(period.title.clone());
        positions.push(period.position);
        sources.push(period.source.as_str().to_owned());

        for old_mod_id in &period.module_ids {
            if let Some(&new_mod_id) = mod_map.get(old_mod_id) {
                pm_period_ids.push(new_id);
                pm_module_ids.push(new_mod_id);
            }
        }
        for old_src_id in &period.source_period_ids {
            if let Some(&new_src_id) = period_map.get(old_src_id) {
                ps_period_ids.push(new_id);
                ps_source_ids.push(new_src_id);
            }
        }
    }

    sqlx::query!(
        "INSERT INTO final_grades.periods (id, course_id, title, position, source)
         SELECT id, $1, title, position, source
         FROM unnest($2::uuid[], $3::text[], $4::integer[], $5::text[])
             AS t(id, title, position, source)",
        to_course_id,
        new_ids.as_slice(),
        titles.as_slice(),
        positions.as_slice(),
        sources.as_slice()
    )
    .execute(&mut *conn)
    .await?;

    if !pm_period_ids.is_empty() {
        sqlx::query!(
            "INSERT INTO final_grades.period_modules (period_id, module_id)
             SELECT period_id, module_id
             FROM unnest($1::uuid[], $2::uuid[]) AS t(period_id, module_id)",
            pm_period_ids.as_slice(),
            pm_module_ids.as_slice()
        )
        .execute(&mut *conn)
        .await?;
    }

    if !ps_period_ids.is_empty() {
        sqlx::query!(
            "INSERT INTO final_grades.period_sources (period_id, source_period_id)
             SELECT period_id, source_period_id
             FROM unnest($1::uuid[], $2::uuid[]) AS t(period_id, source_period_id)",
            ps_period_ids.as_slice(),
            ps_source_ids.as_slice()
        )
        .execute(conn)
        .await?;
    }

    Ok(())
}

pub async fn lock_periods_of_course(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM final_grades.periods WHERE course_id = $1 ORDER BY id FOR UPDATE",
        course_id
    )
    .fetch_all(conn)
    .await
}

pub async fn has_final_grades_in_course(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM final_grades.grades g
               JOIN final_grades.periods p ON p.id = g.period_id
               WHERE p.course_id = $1
                 AND (g.draft_score IS NOT NULL OR g.draft_status IS NOT NULL
                      OR g.draft_comment IS NOT NULL OR g.published_score IS NOT NULL
                      OR g.published_status IS NOT NULL OR g.published_comment IS NOT NULL)
           ) AS "has!""#,
        course_id
    )
    .fetch_one(conn)
    .await
}

pub async fn purge_course(conn: &mut PgConnection, course_id: Uuid) -> Result<u64, sqlx::Error> {
    sqlx::query!(
        "DELETE FROM final_grades.period_sources
         WHERE period_id IN (SELECT id FROM final_grades.periods WHERE course_id = $1)",
        course_id
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "DELETE FROM final_grades.period_modules
         WHERE period_id IN (SELECT id FROM final_grades.periods WHERE course_id = $1)",
        course_id
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "DELETE FROM final_grades.grade_history
         WHERE period_id IN (SELECT id FROM final_grades.periods WHERE course_id = $1)",
        course_id
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "DELETE FROM final_grades.grades
         WHERE period_id IN (SELECT id FROM final_grades.periods WHERE course_id = $1)",
        course_id
    )
    .execute(&mut *conn)
    .await?;
    let result = sqlx::query!(
        "DELETE FROM final_grades.periods WHERE course_id = $1",
        course_id
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

pub struct ExportPublishedRow {
    pub period_id: Uuid,
    pub student_id: Uuid,
    pub value: PublishedFinalGrade,
}

pub async fn published_grades_for_export(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<Vec<ExportPublishedRow>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT g.period_id AS "period_id!",
                  g.student_id AS "student_id!",
                  g.published_score,
                  g.published_status AS "published_status?: FinalStatus"
           FROM final_grades.published_final_grades g
           JOIN final_grades.periods p ON p.id = g.period_id
           WHERE p.course_id = $1
             AND (g.published_score IS NOT NULL OR g.published_status IS NOT NULL)"#,
        course_id
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| ExportPublishedRow {
            period_id: row.period_id,
            student_id: row.student_id,
            value: PublishedFinalGrade {
                score: row.published_score,
                status: row.published_status,
            },
        })
        .collect())
}

pub async fn published_for_plugin(
    conn: &mut PgConnection,
    course_id: Uuid,
    updated_since: Option<DateTime<Utc>>,
    after: Option<(DateTime<Utc>, Uuid, Uuid)>,
    limit: i64,
) -> Result<Vec<PluginPublishedFinalGrade>, sqlx::Error> {
    let (after_at, after_period_id, after_student_id) = match after {
        Some((at, period_id, student_id)) => (Some(at), period_id, student_id),
        None => (None, Uuid::nil(), Uuid::nil()),
    };
    let rows = sqlx::query!(
        r#"SELECT g.period_id AS "period_id!",
                  p.title AS "period_title!",
                  g.student_id AS "student_id!",
                  g.published_score,
                  g.published_status AS "published_status?: FinalStatus",
                  g.published_comment,
                  g.published_at AS "published_at!"
           FROM final_grades.published_final_grades g
           JOIN final_grades.periods p ON p.id = g.period_id
           WHERE p.course_id = $1
             AND g.published_at IS NOT NULL
             AND (g.published_score IS NOT NULL
                  OR g.published_status IS NOT NULL
                  OR g.published_comment IS NOT NULL)
             AND ($2::timestamptz IS NULL OR g.published_at >= $2)
             AND ($3::timestamptz IS NULL
                  OR (g.published_at, g.period_id, g.student_id) > ($3, $4, $5))
           ORDER BY g.published_at ASC, g.period_id ASC, g.student_id ASC
           LIMIT $6"#,
        course_id,
        updated_since,
        after_at,
        after_period_id,
        after_student_id,
        limit
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| PluginPublishedFinalGrade {
            period_id: row.period_id,
            period_title: row.period_title,
            student_id: row.student_id,
            score: row.published_score,
            status: row.published_status,
            comment: row.published_comment,
            published_at: row.published_at,
        })
        .collect())
}
