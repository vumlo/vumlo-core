//! SQL only. Reads lower layers strictly through declared views and writes only `progress.*`.

use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use sqlx::types::Decimal;
use uuid::Uuid;

use activity::CompletionPolicy;

use crate::model::{CompletionMode, ProgressItem};

fn decode_completion_policy(
    kind: &str,
    min_score: Option<Decimal>,
) -> Result<CompletionPolicy, sqlx::Error> {
    match (kind, min_score) {
        ("none", None) => Ok(CompletionPolicy::None),
        ("marked", None) => Ok(CompletionPolicy::Marked),
        ("submitted", None) => Ok(CompletionPolicy::SubmittedOrGraded),
        ("graded", None) => Ok(CompletionPolicy::Graded),
        ("score_at_least", Some(points)) if points > Decimal::ZERO => {
            Ok(CompletionPolicy::ScoreAtLeast(points))
        }
        _ => Err(sqlx::Error::Decode(
            "an item completion policy breaks its constraints".into(),
        )),
    }
}

pub async fn course_mode(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<CompletionMode, sqlx::Error> {
    let mode = sqlx::query_scalar!(
        r#"SELECT completion_mode AS "mode: CompletionMode"
           FROM progress.course_settings
           WHERE course_id = $1"#,
        course_id
    )
    .fetch_optional(conn)
    .await?;
    Ok(mode.unwrap_or_default())
}

pub async fn save_course_mode(
    conn: &mut PgConnection,
    course_id: Uuid,
    mode: CompletionMode,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO progress.course_settings (course_id, completion_mode)
         VALUES ($1, $2)
         ON CONFLICT (course_id) DO UPDATE
         SET completion_mode = EXCLUDED.completion_mode,
             updated_at = now()",
        course_id,
        mode.as_str()
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn copy_settings(
    conn: &mut PgConnection,
    from_course_id: Uuid,
    to_course_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO progress.course_settings (course_id, completion_mode)
         SELECT $2, completion_mode
         FROM progress.course_settings
         WHERE course_id = $1
         ON CONFLICT (course_id) DO UPDATE
         SET completion_mode = EXCLUDED.completion_mode,
             updated_at = now()",
        from_course_id,
        to_course_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn purge_course(conn: &mut PgConnection, course_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM progress.course_completions WHERE course_id = $1",
        course_id
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "DELETE FROM progress.course_settings WHERE course_id = $1",
        course_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Serializes course-completion reads and writes for one `(course_id, student_id)` pair until the
/// transaction ends. Always acquired after `content::lock_facts`.
pub async fn lock_progress_student(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('progress:' || $1::text || ':' || $2::text, 0))",
        course_id.to_string(),
        student_id.to_string()
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Serializes `progress.course_settings` updates against `gradebook` `pass_mark` writes for one
/// course until the transaction ends.
pub async fn lock_settings(conn: &mut PgConnection, course_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('progress_settings:' || $1::text, 0))",
        course_id.to_string()
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn is_regular_published_course(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM teaching.course_list
               WHERE id = $1 AND kind = 'regular' AND status = 'published'
           ) AS "live!""#,
        course_id
    )
    .fetch_one(conn)
    .await
}

pub async fn is_open_regular_course(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM teaching.course_list
               WHERE id = $1 AND kind = 'regular' AND status IN ('published', 'archived')
           ) AS "open!""#,
        course_id
    )
    .fetch_one(conn)
    .await
}

pub async fn is_active_student(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM teaching.effective_members
               WHERE course_id = $1 AND user_id = $2 AND class = 'learner'
           ) AS "active!""#,
        course_id,
        student_id
    )
    .fetch_one(conn)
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

pub async fn active_student_ids_page(
    conn: &mut PgConnection,
    course_id: Uuid,
    after_student_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT user_id AS "user_id!"
           FROM teaching.effective_members
           WHERE course_id = $1
             AND class = 'learner'
             AND ($2::uuid IS NULL OR user_id > $2)
           ORDER BY user_id
           LIMIT $3"#,
        course_id,
        after_student_id,
        limit
    )
    .fetch_all(conn)
    .await
}

pub struct ActiveStudent {
    pub student_id: Uuid,
    pub name: String,
    pub surname: String,
}

pub async fn active_students_matching(
    conn: &mut PgConnection,
    course_id: Uuid,
    pattern: Option<&str>,
) -> Result<Vec<ActiveStudent>, sqlx::Error> {
    sqlx::query_as!(
        ActiveStudent,
        r#"SELECT u.id AS "student_id!",
                  u.name AS "name!",
                  u.surname AS "surname!"
           FROM teaching.effective_members m
           JOIN auth.people u ON u.id = m.user_id
           WHERE m.course_id = $1
             AND m.class = 'learner'
             AND ($2::text IS NULL
                  OR u.name ILIKE $2 ESCAPE '\'
                  OR u.surname ILIKE $2 ESCAPE '\'
                  OR u.email ILIKE $2 ESCAPE '\'
                  OR (u.name || ' ' || u.surname) ILIKE $2 ESCAPE '\')
           ORDER BY u.surname, u.name, u.id"#,
        course_id,
        pattern
    )
    .fetch_all(conn)
    .await
}

pub struct ItemCounts {
    pub tracked_count: i64,
    pub completed_count: i64,
}

pub async fn student_item_counts(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_id: Uuid,
) -> Result<ItemCounts, sqlx::Error> {
    sqlx::query_as!(
        ItemCounts,
        r#"SELECT count(*) AS "tracked_count!",
                  count(*) FILTER (WHERE f.completed_at IS NOT NULL) AS "completed_count!"
           FROM content.item_list i
           JOIN content.module_list m ON m.id = i.module_id
           LEFT JOIN content.module_list p ON p.id = m.parent_id
           LEFT JOIN content.fact_list f ON f.item_id = i.id AND f.student_id = $2
           WHERE i.course_id = $1
             AND i.status = 'published'
             AND (i.publish_at IS NULL OR i.publish_at <= now())
             AND i.completion_policy <> 'none'
             AND m.status = 'published'
             AND (m.publish_at IS NULL OR m.publish_at <= now())
             AND (p.id IS NULL
                  OR (p.status = 'published' AND (p.publish_at IS NULL OR p.publish_at <= now())))"#,
        course_id,
        student_id
    )
    .fetch_one(conn)
    .await
}

pub async fn visible_tracked_item_count(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "tracked_count!"
           FROM content.item_list i
           JOIN content.module_list m ON m.id = i.module_id
           LEFT JOIN content.module_list p ON p.id = m.parent_id
           WHERE i.course_id = $1
             AND i.status = 'published'
             AND (i.publish_at IS NULL OR i.publish_at <= now())
             AND i.completion_policy <> 'none'
             AND m.status = 'published'
             AND (m.publish_at IS NULL OR m.publish_at <= now())
             AND (p.id IS NULL
                  OR (p.status = 'published' AND (p.publish_at IS NULL OR p.publish_at <= now())))"#,
        course_id
    )
    .fetch_one(conn)
    .await
}

pub struct StudentCompletedCount {
    pub student_id: Uuid,
    pub completed_count: i64,
}

pub async fn student_completed_counts(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_ids: Option<&[Uuid]>,
) -> Result<Vec<StudentCompletedCount>, sqlx::Error> {
    sqlx::query_as!(
        StudentCompletedCount,
        r#"SELECT f.student_id AS "student_id!",
                  count(*) AS "completed_count!"
           FROM content.item_list i
           JOIN content.module_list m ON m.id = i.module_id
           LEFT JOIN content.module_list p ON p.id = m.parent_id
           JOIN content.fact_list f ON f.item_id = i.id
           WHERE i.course_id = $1
             AND ($2::uuid[] IS NULL OR f.student_id = ANY($2))
             AND i.status = 'published'
             AND (i.publish_at IS NULL OR i.publish_at <= now())
             AND i.completion_policy <> 'none'
             AND m.status = 'published'
             AND (m.publish_at IS NULL OR m.publish_at <= now())
             AND (p.id IS NULL
                  OR (p.status = 'published' AND (p.publish_at IS NULL OR p.publish_at <= now())))
             AND f.completed_at IS NOT NULL
           GROUP BY f.student_id"#,
        course_id,
        student_ids
    )
    .fetch_all(conn)
    .await
}

pub async fn visible_tracked_items(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<Vec<ProgressItem>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT i.id AS "id!",
                  i.module_id AS "module_id!",
                  i.title AS "title!",
                  i.type AS "item_type!",
                  i.completion_policy AS "completion_policy!",
                  i.completion_min_score
           FROM content.item_list i
           JOIN content.module_list m ON m.id = i.module_id
           LEFT JOIN content.module_list p ON p.id = m.parent_id
           WHERE i.course_id = $1
             AND i.status = 'published'
             AND (i.publish_at IS NULL OR i.publish_at <= now())
             AND i.completion_policy <> 'none'
             AND m.status = 'published'
             AND (m.publish_at IS NULL OR m.publish_at <= now())
             AND (p.id IS NULL
                  OR (p.status = 'published' AND (p.publish_at IS NULL OR p.publish_at <= now())))
           ORDER BY COALESCE(p.position, m.position), m.parent_id NULLS FIRST, m.position,
                    i.position, i.id"#,
        course_id
    )
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(ProgressItem {
                id: row.id,
                module_id: row.module_id,
                title: row.title,
                item_type: row.item_type,
                completion_policy: decode_completion_policy(
                    &row.completion_policy,
                    row.completion_min_score,
                )?,
            })
        })
        .collect()
}

pub struct FactPair {
    pub item_id: Uuid,
    pub student_id: Uuid,
}

pub async fn course_fact_pairs(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<Vec<FactPair>, sqlx::Error> {
    sqlx::query_as!(
        FactPair,
        r#"SELECT f.item_id AS "item_id!",
                  f.student_id AS "student_id!"
           FROM content.fact_list f
           JOIN content.item_list i ON i.id = f.item_id
           WHERE i.course_id = $1
           ORDER BY f.item_id, f.student_id"#,
        course_id
    )
    .fetch_all(conn)
    .await
}

pub struct ItemFactCompletion {
    pub item_id: Uuid,
    pub student_id: Uuid,
    pub completed_at: DateTime<Utc>,
}

pub async fn item_completions_for(
    conn: &mut PgConnection,
    item_ids: &[Uuid],
    student_ids: &[Uuid],
) -> Result<Vec<ItemFactCompletion>, sqlx::Error> {
    sqlx::query_as!(
        ItemFactCompletion,
        r#"SELECT item_id AS "item_id!",
                  student_id AS "student_id!",
                  completed_at AS "completed_at!"
           FROM content.fact_list
           WHERE item_id = ANY($1)
             AND student_id = ANY($2)
             AND completed_at IS NOT NULL"#,
        item_ids,
        student_ids
    )
    .fetch_all(conn)
    .await
}

pub struct CourseCompletionRow {
    pub student_id: Uuid,
    pub completed_at: DateTime<Utc>,
}

pub async fn course_completions_for(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_ids: &[Uuid],
) -> Result<Vec<CourseCompletionRow>, sqlx::Error> {
    sqlx::query_as!(
        CourseCompletionRow,
        r#"SELECT student_id,
                  completed_at AS "completed_at!"
           FROM progress.course_completions
           WHERE course_id = $1
             AND student_id = ANY($2)
             AND completed_at IS NOT NULL"#,
        course_id,
        student_ids
    )
    .fetch_all(conn)
    .await
}

pub struct CompletionRecord {
    pub completed_at: Option<DateTime<Utc>>,
    pub completed_announced_at: Option<DateTime<Utc>>,
}

pub async fn find_completion(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_id: Uuid,
) -> Result<Option<CompletionRecord>, sqlx::Error> {
    sqlx::query_as!(
        CompletionRecord,
        "SELECT completed_at, completed_announced_at
         FROM progress.course_completions
         WHERE course_id = $1 AND student_id = $2",
        course_id,
        student_id
    )
    .fetch_optional(conn)
    .await
}

pub async fn mark_course_completed(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO progress.course_completions AS cc
             (course_id, student_id, completed_at, completed_announced_at)
         VALUES ($1, $2, now(), now())
         ON CONFLICT (course_id, student_id) DO UPDATE
         SET completed_at = COALESCE(cc.completed_at, now()),
             completed_announced_at = COALESCE(cc.completed_announced_at, cc.completed_at, now()),
             updated_at = now()",
        course_id,
        student_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn clear_course_completed(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE progress.course_completions
         SET completed_at = NULL, updated_at = now()
         WHERE course_id = $1 AND student_id = $2 AND completed_at IS NOT NULL",
        course_id,
        student_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn clear_course_completions_in_off_mode(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE progress.course_completions
         SET completed_at = NULL, updated_at = now()
         WHERE course_id = $1 AND completed_at IS NOT NULL",
        course_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn clear_inactive_student_completions(
    conn: &mut PgConnection,
    course_id: Uuid,
    active_students: &[Uuid],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE progress.course_completions
         SET completed_at = NULL, updated_at = now()
         WHERE course_id = $1
           AND completed_at IS NOT NULL
           AND NOT (student_id = ANY($2))",
        course_id,
        active_students
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn delete_non_live_course_completions(
    conn: &mut PgConnection,
    course_id: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM progress.course_completions pc
         WHERE ($1::uuid IS NULL OR pc.course_id = $1)
           AND NOT EXISTS (
               SELECT 1 FROM teaching.course_list c
               WHERE c.id = pc.course_id
                 AND c.kind = 'regular'
                 AND c.status IN ('published', 'archived')
           )",
        course_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn rebuildable_course_ids(
    conn: &mut PgConnection,
    course_id: Option<Uuid>,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT id AS "id!"
           FROM teaching.course_list
           WHERE ($1::uuid IS NULL OR id = $1)
             AND kind = 'regular'
             AND status IN ('published', 'archived')
           ORDER BY id"#,
        course_id
    )
    .fetch_all(conn)
    .await
}
