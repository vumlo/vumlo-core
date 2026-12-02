//! SQL only. Every function takes the connection it runs on and never begins a transaction.

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Map, Value};
use sqlx::PgConnection;
use sqlx::types::Json;
use uuid::Uuid;

use sqlx::types::Decimal;

use activity::{CompletionPolicy, Kind, MaxPoints};

use super::model::{
    Access, Assignment, AssignmentSummary, DraftItem, FactScope, Item, ItemKind, ItemStatus,
    ItemSummary, Module, ModuleStatus, NextDeadline, OnDeadline, OpenAssignment, PublishedSlot,
    SourceFact, SubmissionSettings, TemplateCounts,
};
use super::rules::{Condition, Facts, Node, Rules};
use access::Release;

type Body = Json<Map<String, Value>>;

/// A module together with the release state of its parent, if it has one.
pub struct ModuleRow {
    pub module: Module,
    pub parent: Option<Release>,
}

/// An item together with the release state of its module and of that module's parent, if any.
pub struct ItemRow {
    pub item: Item,
    pub module: Release,
    pub module_parent: Option<Release>,
}

/// One row of the tree query: a module, its parent's state and at most one of its items.
pub struct TreeRow {
    pub module: Module,
    pub parent: Option<Release>,
    pub item: Option<ItemSummary>,
}

/// The columns of `content.modules`, as the queries that return a whole module give them.
struct RawModule {
    id: Uuid,
    course_id: Uuid,
    parent_id: Option<Uuid>,
    position: i32,
    title: String,
    status: ModuleStatus,
    publish_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<RawModule> for Module {
    fn from(raw: RawModule) -> Self {
        Self {
            id: raw.id,
            course_id: raw.course_id,
            parent_id: raw.parent_id,
            position: raw.position,
            title: raw.title,
            status: raw.status,
            publish_at: raw.publish_at,
            created_at: raw.created_at,
            updated_at: raw.updated_at,
            access: Access::default(),
        }
    }
}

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

fn encode_completion_policy(policy: CompletionPolicy) -> (&'static str, Option<Decimal>) {
    match policy {
        CompletionPolicy::None => ("none", None),
        CompletionPolicy::Marked => ("marked", None),
        CompletionPolicy::SubmittedOrGraded => ("submitted", None),
        CompletionPolicy::Graded => ("graded", None),
        CompletionPolicy::ScoreAtLeast(points) => ("score_at_least", Some(points)),
    }
}

struct RawItem {
    id: Uuid,
    module_id: Uuid,
    course_id: Uuid,
    position: i32,
    kind: ItemKind,
    item_type: Kind,
    title: String,
    body: Body,
    status: ItemStatus,
    publish_at: Option<DateTime<Utc>>,
    completion_policy: String,
    completion_min_score: Option<Decimal>,
    published_title: Option<String>,
    published_body: Option<Body>,
    last_published_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

/// The three columns of the published slot are set together (a CHECK of the table).
fn published_slot(
    title: Option<String>,
    body: Option<Body>,
    at: Option<DateTime<Utc>>,
) -> Option<PublishedSlot> {
    Some(PublishedSlot {
        title: title?,
        body: body?.0,
        at: at?,
    })
}

impl TryFrom<RawItem> for Item {
    type Error = sqlx::Error;

    fn try_from(raw: RawItem) -> Result<Self, Self::Error> {
        let completion_policy =
            decode_completion_policy(&raw.completion_policy, raw.completion_min_score)?;
        Ok(Self {
            id: raw.id,
            module_id: raw.module_id,
            course_id: raw.course_id,
            position: raw.position,
            kind: raw.kind,
            item_type: raw.item_type,
            title: raw.title,
            body: raw.body.0,
            status: raw.status,
            publish_at: raw.publish_at,
            completion_policy,
            assignment: None,
            published: published_slot(
                raw.published_title,
                raw.published_body,
                raw.last_published_at,
            ),
            created_at: raw.created_at,
            updated_at: raw.updated_at,
            access: Access::default(),
        })
    }
}

/// The columns of `content.assignments` as a LEFT JOIN returns them: all `None` for a `text` item.
struct JoinedAssignment {
    assignment_type: Option<activity::GradedKind>,
    config: Option<Body>,
    max_points: Option<MaxPoints>,
    is_bonus: Option<bool>,
    settings: SubmissionSettings,
    class_on: Option<NaiveDate>,
}

impl JoinedAssignment {
    fn full(self) -> Option<Assignment> {
        Some(Assignment {
            assignment_type: self.assignment_type?,
            config: self.config?.0,
            max_points: self.max_points?,
            is_bonus: self.is_bonus?,
            settings: self.settings,
            class_on: self.class_on,
        })
    }

    fn summary(self) -> Option<AssignmentSummary> {
        Some(AssignmentSummary {
            assignment_type: self.assignment_type?,
            max_points: self.max_points?,
            is_bonus: self.is_bonus?,
            settings: self.settings,
        })
    }
}

fn release(status: Option<ModuleStatus>, publish_at: Option<DateTime<Utc>>) -> Option<Release> {
    status.map(|status| Release {
        published: status == ModuleStatus::Published,
        publish_at,
    })
}

// ---------------------------------------------------------------------------------------------
// Modules
// ---------------------------------------------------------------------------------------------

/// Inserts a module as the last of its siblings: the top-level modules of the course when
/// `parent_id` is `None`, otherwise the sub-modules of that parent. Two concurrent inserts can
/// pick the same position; the deferred unique constraint then fails one of them at commit.
pub async fn insert_module(
    conn: &mut PgConnection,
    id: Uuid,
    course_id: Uuid,
    parent_id: Option<Uuid>,
    title: &str,
) -> Result<Module, sqlx::Error> {
    sqlx::query_as!(
        RawModule,
        r#"INSERT INTO content.modules (id, course_id, parent_id, position, title)
           VALUES ($1, $2, $3::uuid,
                   COALESCE((SELECT max(position) FROM content.modules
                             WHERE course_id = $2 AND parent_id IS NOT DISTINCT FROM $3::uuid), 0) + 1,
                   $4)
           RETURNING id, course_id, parent_id, position, title,
                     status AS "status: ModuleStatus", publish_at, created_at, updated_at"#,
        id,
        course_id,
        parent_id,
        title
    )
    .fetch_one(conn)
    .await
    .map(Module::from)
}

pub async fn find_module(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<ModuleRow>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT m.id, m.course_id, m.parent_id, m.position, m.title,
                  m.status AS "status: ModuleStatus", m.publish_at, m.created_at, m.updated_at,
                  p.status AS "parent_status?: ModuleStatus", p.publish_at AS parent_publish_at
           FROM content.modules m
           LEFT JOIN content.modules p ON p.id = m.parent_id
           WHERE m.id = $1"#,
        id
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|row| ModuleRow {
        module: Module {
            id: row.id,
            course_id: row.course_id,
            parent_id: row.parent_id,
            position: row.position,
            title: row.title,
            status: row.status,
            publish_at: row.publish_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
            access: Access::default(),
        },
        parent: release(row.parent_status, row.parent_publish_at),
    }))
}

/// `title` is kept when `None`; `publish_at` is changed only when `set_publish_at` is true.
pub async fn update_module(
    conn: &mut PgConnection,
    id: Uuid,
    title: Option<&str>,
    set_publish_at: bool,
    publish_at: Option<DateTime<Utc>>,
) -> Result<Option<Module>, sqlx::Error> {
    let raw = sqlx::query_as!(
        RawModule,
        r#"UPDATE content.modules
           SET title = COALESCE($2::text, title),
               publish_at = CASE WHEN $3 THEN $4::timestamptz ELSE publish_at END,
               updated_at = now()
           WHERE id = $1
           RETURNING id, course_id, parent_id, position, title,
                     status AS "status: ModuleStatus", publish_at, created_at, updated_at"#,
        id,
        title,
        set_publish_at,
        publish_at
    )
    .fetch_optional(conn)
    .await?;
    Ok(raw.map(Module::from))
}

pub async fn delete_module(conn: &mut PgConnection, id: Uuid) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!("DELETE FROM content.modules WHERE id = $1", id)
        .execute(conn)
        .await?;
    Ok(result.rows_affected())
}

/// Renumbers one sibling sequence of modules 1, 2, 3 … in the order it has, so that a delete leaves
/// no gap (ADR-0020). The unique key on the position is deferred, so the rewrite may pass through
/// duplicates. The rows are not touched otherwise: their `updated_at` stays.
pub async fn compact_modules(
    conn: &mut PgConnection,
    course_id: Uuid,
    parent_id: Option<Uuid>,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "UPDATE content.modules m SET position = r.rn
         FROM (SELECT id, (row_number() OVER (ORDER BY position))::int AS rn
               FROM content.modules
               WHERE course_id = $1 AND parent_id IS NOT DISTINCT FROM $2::uuid) r
         WHERE m.id = r.id AND m.position <> r.rn",
        course_id,
        parent_id
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// Like [`compact_modules`] for the items of one module.
pub async fn compact_items(conn: &mut PgConnection, module_id: Uuid) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "UPDATE content.items i SET position = r.rn
         FROM (SELECT id, (row_number() OVER (ORDER BY position))::int AS rn
               FROM content.items WHERE module_id = $1) r
         WHERE i.id = r.id AND i.position <> r.rn",
        module_id
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// The ids of one sibling sequence: the top-level modules of the course, or the sub-modules of a
/// parent.
pub async fn module_ids(
    conn: &mut PgConnection,
    course_id: Uuid,
    parent_id: Option<Uuid>,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM content.modules
         WHERE course_id = $1 AND parent_id IS NOT DISTINCT FROM $2::uuid",
        course_id,
        parent_id
    )
    .fetch_all(conn)
    .await
}

/// Gives `ids[0]` position 1, `ids[1]` position 2 and so on, within one sibling sequence.
/// Returns how many rows were rewritten.
pub async fn reorder_modules(
    conn: &mut PgConnection,
    course_id: Uuid,
    parent_id: Option<Uuid>,
    ids: &[Uuid],
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "UPDATE content.modules m SET position = o.pos::int, updated_at = now()
         FROM unnest($3::uuid[]) WITH ORDINALITY AS o(id, pos)
         WHERE m.id = o.id AND m.course_id = $1 AND m.parent_id IS NOT DISTINCT FROM $2::uuid",
        course_id,
        parent_id,
        ids
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// Publishes a draft module. `None` when it was not a draft, so nothing is touched.
pub async fn publish_module(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<Module>, sqlx::Error> {
    let raw = sqlx::query_as!(
        RawModule,
        r#"UPDATE content.modules SET status = 'published', updated_at = now()
           WHERE id = $1 AND status = 'draft'
           RETURNING id, course_id, parent_id, position, title,
                     status AS "status: ModuleStatus", publish_at, created_at, updated_at"#,
        id
    )
    .fetch_optional(conn)
    .await?;
    Ok(raw.map(Module::from))
}

pub async fn publish_draft_submodules(
    conn: &mut PgConnection,
    parent_id: Uuid,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "UPDATE content.modules SET status = 'published', updated_at = now()
         WHERE parent_id = $1 AND status = 'draft'",
        parent_id
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// Publishes the draft items of a module and of its sub-modules and answers them as published.
pub async fn publish_draft_items_below(
    conn: &mut PgConnection,
    module_id: Uuid,
) -> Result<Vec<Item>, sqlx::Error> {
    let raws = sqlx::query_as!(
        RawItem,
        r#"UPDATE content.items
           SET status = 'published', published_title = title, published_body = body,
               last_published_at = now(), updated_at = now()
           WHERE status = 'draft'
             AND (module_id = $1
                  OR module_id IN (SELECT id FROM content.modules WHERE parent_id = $1))
           RETURNING id, module_id, course_id, position, kind AS "kind: ItemKind",
                     type AS "item_type: activity::Kind", title,
                     body AS "body: Body", status AS "status: ItemStatus", publish_at,
                     completion_policy, completion_min_score,
                     published_title, published_body AS "published_body?: Body",
                     last_published_at, created_at, updated_at"#,
        module_id
    )
    .fetch_all(conn)
    .await?;
    raws.into_iter().map(Item::try_from).collect()
}

// ---------------------------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------------------------

/// Inserts an item as the last of its module. It is an assignment when its type has points, a
/// resource otherwise.
#[allow(clippy::too_many_arguments)]
pub async fn insert_item(
    conn: &mut PgConnection,
    id: Uuid,
    module_id: Uuid,
    course_id: Uuid,
    item_type: Kind,
    title: &str,
    body: &Map<String, Value>,
    completion_policy: CompletionPolicy,
) -> Result<Item, sqlx::Error> {
    let kind = if item_type.graded().is_some() {
        ItemKind::Assignment
    } else {
        ItemKind::Resource
    };
    let (policy_kind, min_score) = encode_completion_policy(completion_policy);
    let raw = sqlx::query_as!(
        RawItem,
        r#"INSERT INTO content.items
               (id, module_id, course_id, position, kind, type, title, body,
                completion_policy, completion_min_score)
           VALUES ($1, $2, $3,
                   COALESCE((SELECT max(position) FROM content.items WHERE module_id = $2), 0) + 1,
                   $4, $7, $5, $6, $8, $9)
           RETURNING id, module_id, course_id, position, kind AS "kind: ItemKind",
                     type AS "item_type: activity::Kind", title,
                     body AS "body: Body", status AS "status: ItemStatus", publish_at,
                     completion_policy, completion_min_score,
                     published_title, published_body AS "published_body?: Body",
                     last_published_at, created_at, updated_at"#,
        id,
        module_id,
        course_id,
        kind.as_str(),
        title,
        Json(body) as Json<&Map<String, Value>>,
        item_type.id(),
        policy_kind,
        min_score
    )
    .fetch_one(conn)
    .await?;
    raw.try_into()
}

pub async fn find_item(conn: &mut PgConnection, id: Uuid) -> Result<Option<ItemRow>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT i.id, i.module_id, i.course_id, i.position, i.kind AS "kind: ItemKind",
                  i.type AS "item_type: activity::Kind", i.title,
                  i.body AS "body: Body", i.status AS "status: ItemStatus", i.publish_at,
                  i.completion_policy, i.completion_min_score,
                  i.published_title, i.published_body AS "published_body?: Body",
                  i.last_published_at,
                  i.created_at, i.updated_at,
                  m.status AS "module_status: ModuleStatus", m.publish_at AS module_publish_at,
                  p.status AS "parent_status?: ModuleStatus", p.publish_at AS parent_publish_at,
                  CASE WHEN a.item_id IS NOT NULL THEN i.type END
                      AS "assignment_type?: activity::GradedKind",
                  a.config AS "assignment_config?: Body",
                  a.max_points AS "assignment_max_points?: MaxPoints",
                  a.is_bonus AS "assignment_is_bonus?",
                  a.class_on AS assignment_class_on,
                  a.due_at AS assignment_due_at,
                  a.on_deadline AS "assignment_on_deadline?: OnDeadline",
                  a.accept_late AS assignment_accept_late,
                  a.late_until AS assignment_late_until,
                  a.max_attempts AS assignment_max_attempts
           FROM content.items i
           JOIN content.modules m ON m.id = i.module_id
           LEFT JOIN content.modules p ON p.id = m.parent_id
           LEFT JOIN content.assignments a ON a.item_id = i.id
           WHERE i.id = $1"#,
        id
    )
    .fetch_optional(conn)
    .await?;
    row.map(|row| {
        let completion_policy =
            decode_completion_policy(&row.completion_policy, row.completion_min_score)?;
        Ok(ItemRow {
            item: Item {
                id: row.id,
                module_id: row.module_id,
                course_id: row.course_id,
                position: row.position,
                kind: row.kind,
                item_type: row.item_type,
                title: row.title,
                body: row.body.0,
                status: row.status,
                publish_at: row.publish_at,
                completion_policy,
                assignment: JoinedAssignment {
                    assignment_type: row.assignment_type,
                    config: row.assignment_config,
                    max_points: row.assignment_max_points,
                    is_bonus: row.assignment_is_bonus,
                    settings: SubmissionSettings {
                        due_at: row.assignment_due_at,
                        on_deadline: row.assignment_on_deadline,
                        accept_late: row.assignment_accept_late,
                        late_until: row.assignment_late_until,
                        max_attempts: row.assignment_max_attempts,
                    },
                    class_on: row.assignment_class_on,
                }
                .full(),
                published: published_slot(
                    row.published_title,
                    row.published_body,
                    row.last_published_at,
                ),
                created_at: row.created_at,
                updated_at: row.updated_at,
                access: Access::default(),
            },
            module: Release {
                published: row.module_status == ModuleStatus::Published,
                publish_at: row.module_publish_at,
            },
            module_parent: release(row.parent_status, row.parent_publish_at),
        })
    })
    .transpose()
}

/// Reads the current completion policy of an item (used after taking a row lock so READ COMMITTED
/// callers see the latest committed policy).
pub async fn item_completion_policy(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<CompletionPolicy>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT completion_policy, completion_min_score FROM content.items WHERE id = $1",
        id
    )
    .fetch_optional(conn)
    .await?;
    row.map(|row| decode_completion_policy(&row.completion_policy, row.completion_min_score))
        .transpose()
}

/// `title`, `body`, and `completion_policy` are kept when `None`; `publish_at` is changed only
/// when `set_publish_at`.
#[allow(clippy::too_many_arguments)]
pub async fn update_item(
    conn: &mut PgConnection,
    id: Uuid,
    title: Option<&str>,
    body: Option<&Map<String, Value>>,
    set_publish_at: bool,
    publish_at: Option<DateTime<Utc>>,
    completion_policy: Option<CompletionPolicy>,
) -> Result<Option<Item>, sqlx::Error> {
    let (set_policy, policy_kind, min_score) = match completion_policy {
        Some(policy) => {
            let (kind, score) = encode_completion_policy(policy);
            (true, Some(kind), score)
        }
        None => (false, None, None),
    };
    let raw = sqlx::query_as!(
        RawItem,
        r#"UPDATE content.items
           SET title = COALESCE($2::text, title),
               body = COALESCE($3::jsonb, body),
               publish_at = CASE WHEN $4 THEN $5::timestamptz ELSE publish_at END,
               completion_policy = CASE WHEN $6 THEN COALESCE($7::text, completion_policy) ELSE completion_policy END,
               completion_min_score = CASE WHEN $6 THEN $8::numeric ELSE completion_min_score END,
               updated_at = now()
           WHERE id = $1
           RETURNING id, module_id, course_id, position, kind AS "kind: ItemKind",
                     type AS "item_type: activity::Kind", title,
                     body AS "body: Body", status AS "status: ItemStatus", publish_at,
                     completion_policy, completion_min_score,
                     published_title, published_body AS "published_body?: Body",
                     last_published_at, created_at, updated_at"#,
        id,
        title,
        body.map(Json) as Option<Json<&Map<String, Value>>>,
        set_publish_at,
        publish_at,
        set_policy,
        policy_kind,
        min_score
    )
    .fetch_optional(conn)
    .await?;
    raw.map(Item::try_from).transpose()
}

pub async fn delete_item(conn: &mut PgConnection, id: Uuid) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!("DELETE FROM content.items WHERE id = $1", id)
        .execute(conn)
        .await?;
    Ok(result.rows_affected())
}

pub async fn item_ids(conn: &mut PgConnection, module_id: Uuid) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM content.items WHERE module_id = $1",
        module_id
    )
    .fetch_all(conn)
    .await
}

/// Gives `ids[0]` position 1, `ids[1]` position 2 and so on. Returns how many rows were rewritten.
pub async fn reorder_items(
    conn: &mut PgConnection,
    module_id: Uuid,
    ids: &[Uuid],
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "UPDATE content.items i SET position = o.pos::int, updated_at = now()
         FROM unnest($2::uuid[]) WITH ORDINALITY AS o(id, pos)
         WHERE i.id = o.id AND i.module_id = $1",
        module_id,
        ids
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// Publishes a draft item: its working title and body become what students read (ADR-0049).
/// `None` when it was not a draft, so nothing is touched.
pub async fn publish_item(conn: &mut PgConnection, id: Uuid) -> Result<Option<Item>, sqlx::Error> {
    let raw = sqlx::query_as!(
        RawItem,
        r#"UPDATE content.items
           SET status = 'published', published_title = title, published_body = body,
               last_published_at = now(), updated_at = now()
           WHERE id = $1 AND status = 'draft'
           RETURNING id, module_id, course_id, position, kind AS "kind: ItemKind",
                     type AS "item_type: activity::Kind", title,
                     body AS "body: Body", status AS "status: ItemStatus", publish_at,
                     completion_policy, completion_min_score,
                     published_title, published_body AS "published_body?: Body",
                     last_published_at, created_at, updated_at"#,
        id
    )
    .fetch_optional(conn)
    .await?;
    raw.map(Item::try_from).transpose()
}

/// Marks the published assignments that students can see at `now` and that were never announced,
/// and answers them as `(assignment id, course id)` (ADR-0091). Visible is the rule of `tree`: the
/// course is published and so are the module and its parent, and no `publish_at` on the path lies
/// after `now`. `SKIP LOCKED` leaves a row another transaction is publishing to that transaction.
/// With `course_id`, only that course.
pub async fn claim_unannounced(
    conn: &mut PgConnection,
    now: DateTime<Utc>,
    course_id: Option<Uuid>,
) -> Result<Vec<(Uuid, Uuid)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"UPDATE content.items
           SET announced_at = $1
           WHERE id IN (
               SELECT i.id
               FROM content.items i
               JOIN content.modules m ON m.id = i.module_id
               LEFT JOIN content.modules p ON p.id = m.parent_id
               JOIN teaching.course_list c ON c.id = i.course_id
               WHERE i.kind = 'assignment' AND i.status = 'published' AND i.announced_at IS NULL
                 AND ($2::uuid IS NULL OR i.course_id = $2)
                 AND c.kind = 'regular' AND c.status = 'published'
                 AND (i.publish_at IS NULL OR i.publish_at <= $1)
                 AND m.status = 'published' AND (m.publish_at IS NULL OR m.publish_at <= $1)
                 AND (p.id IS NULL
                      OR (p.status = 'published' AND (p.publish_at IS NULL OR p.publish_at <= $1)))
               FOR UPDATE OF i SKIP LOCKED)
           RETURNING id, course_id"#,
        now,
        course_id
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.id, row.course_id))
        .collect())
}

/// Publishes the working title and body of a published item (ADR-0049). `None` when the item is
/// a draft or gone.
pub async fn publish_revision(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<Item>, sqlx::Error> {
    let raw = sqlx::query_as!(
        RawItem,
        r#"UPDATE content.items
           SET published_title = title, published_body = body, last_published_at = now(),
               updated_at = now()
           WHERE id = $1 AND status = 'published'
           RETURNING id, module_id, course_id, position, kind AS "kind: ItemKind",
                     type AS "item_type: activity::Kind", title,
                     body AS "body: Body", status AS "status: ItemStatus", publish_at,
                     completion_policy, completion_min_score,
                     published_title, published_body AS "published_body?: Body",
                     last_published_at, created_at, updated_at"#,
        id
    )
    .fetch_optional(conn)
    .await?;
    raw.map(Item::try_from).transpose()
}

// ---------------------------------------------------------------------------------------------
// The tree
// ---------------------------------------------------------------------------------------------

/// Every module of the course with its items, one row per (module, item) and one row for a module
/// without items. Top-level modules come in position order, each directly followed by its
/// sub-modules in position order; the items of one module come in position order.
///
/// With `open_at`, only rows a student may see at that moment are returned: the module and its
/// parent are published and not scheduled later, and so is each item. `policy` checks every row
/// again; this filter keeps a course page from loading what it would then drop.
pub async fn tree(
    conn: &mut PgConnection,
    course_id: Uuid,
    open_at: Option<DateTime<Utc>>,
) -> Result<Vec<TreeRow>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT m.id, m.course_id, m.parent_id, m.position, m.title,
                  m.status AS "status: ModuleStatus", m.publish_at, m.created_at, m.updated_at,
                  p.status AS "parent_status?: ModuleStatus", p.publish_at AS parent_publish_at,
                  i.id AS "item_id?", i.kind AS "item_kind?: ItemKind",
                  i.type AS "item_type?: activity::Kind",
                  CASE WHEN $2::timestamptz IS NULL THEN i.title ELSE i.published_title END
                      AS "item_title?",
                  i.status AS "item_status?: ItemStatus", i.publish_at AS item_publish_at,
                  i.position AS "item_position?",
                  i.completion_policy AS "item_completion_policy?",
                  i.completion_min_score AS item_completion_min_score,
                  CASE WHEN a.item_id IS NOT NULL THEN i.type END
                      AS "assignment_type?: activity::GradedKind",
                  a.max_points AS "assignment_max_points?: MaxPoints",
                  a.is_bonus AS "assignment_is_bonus?",
                  a.due_at AS assignment_due_at,
                  a.on_deadline AS "assignment_on_deadline?: OnDeadline",
                  a.accept_late AS assignment_accept_late,
                  a.late_until AS assignment_late_until,
                  a.max_attempts AS assignment_max_attempts
           FROM content.modules m
           LEFT JOIN content.modules p ON p.id = m.parent_id
           LEFT JOIN content.items i
                  ON i.module_id = m.id
                 AND ($2::timestamptz IS NULL
                      OR (i.status = 'published' AND (i.publish_at IS NULL OR i.publish_at <= $2)))
           LEFT JOIN content.assignments a ON a.item_id = i.id
           WHERE m.course_id = $1
             AND ($2::timestamptz IS NULL
                  OR (m.status = 'published' AND (m.publish_at IS NULL OR m.publish_at <= $2)
                      AND (p.id IS NULL
                           OR (p.status = 'published' AND (p.publish_at IS NULL OR p.publish_at <= $2)))))
           ORDER BY COALESCE(p.position, m.position), m.parent_id NULLS FIRST, m.position, i.position"#,
        course_id,
        open_at
    )
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|row| {
            let item = match (
                row.item_id,
                row.item_kind,
                row.item_type,
                row.item_title,
                row.item_status,
                row.item_completion_policy,
            ) {
                (
                    Some(id),
                    Some(kind),
                    Some(item_type),
                    Some(title),
                    Some(status),
                    Some(policy_kind),
                ) => Some(ItemSummary {
                    id,
                    kind,
                    item_type,
                    title,
                    status,
                    publish_at: row.item_publish_at,
                    position: row.item_position.unwrap_or_default(),
                    completion_policy: decode_completion_policy(
                        &policy_kind,
                        row.item_completion_min_score,
                    )?,
                    assignment: JoinedAssignment {
                        assignment_type: row.assignment_type,
                        config: None,
                        max_points: row.assignment_max_points,
                        is_bonus: row.assignment_is_bonus,
                        settings: SubmissionSettings {
                            due_at: row.assignment_due_at,
                            on_deadline: row.assignment_on_deadline,
                            accept_late: row.assignment_accept_late,
                            late_until: row.assignment_late_until,
                            max_attempts: row.assignment_max_attempts,
                        },
                        class_on: None,
                    }
                    .summary(),
                    access: Access::default(),
                }),
                _ => None,
            };
            Ok(TreeRow {
                module: Module {
                    id: row.id,
                    course_id: row.course_id,
                    parent_id: row.parent_id,
                    position: row.position,
                    title: row.title,
                    status: row.status,
                    publish_at: row.publish_at,
                    created_at: row.created_at,
                    updated_at: row.updated_at,
                    access: Access::default(),
                },
                parent: release(row.parent_status, row.parent_publish_at),
                item,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Assignments
// ---------------------------------------------------------------------------------------------

/// An assignment with its course and the release state of every row on the path to it, which
/// `policy` needs to decide whether a student may see it. No body: callers on a hot path (a draft
/// autosave) must not load a document they do not use.
pub struct AssignmentContext {
    pub course_id: Uuid,
    pub assignment_type: activity::GradedKind,
    pub item: Release,
    /// The module the item is in.
    pub module: Release,
    /// That module's parent, when the module is a sub-module.
    pub module_parent: Option<Release>,
}

pub async fn find_assignment_context(
    conn: &mut PgConnection,
    assignment_id: Uuid,
) -> Result<Option<AssignmentContext>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT i.course_id, i.type AS "assignment_type: activity::GradedKind",
                  i.status = 'published' AS "item_published!", i.publish_at AS item_publish_at,
                  m.status = 'published' AS "module_published!", m.publish_at AS module_publish_at,
                  p.status = 'published' AS "parent_published?", p.publish_at AS parent_publish_at
           FROM content.assignments a
           JOIN content.items i ON i.id = a.item_id
           JOIN content.modules m ON m.id = i.module_id
           LEFT JOIN content.modules p ON p.id = m.parent_id
           WHERE a.item_id = $1"#,
        assignment_id
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|row| AssignmentContext {
        course_id: row.course_id,
        assignment_type: row.assignment_type,
        item: Release {
            published: row.item_published,
            publish_at: row.item_publish_at,
        },
        module: Release {
            published: row.module_published,
            publish_at: row.module_publish_at,
        },
        module_parent: row.parent_published.map(|published| Release {
            published,
            publish_at: row.parent_publish_at,
        }),
    }))
}

struct RawAssignment {
    assignment_type: activity::GradedKind,
    config: Body,
    max_points: MaxPoints,
    is_bonus: bool,
    due_at: Option<DateTime<Utc>>,
    on_deadline: Option<OnDeadline>,
    accept_late: Option<bool>,
    late_until: Option<DateTime<Utc>>,
    max_attempts: Option<i32>,
    class_on: Option<NaiveDate>,
}

impl From<RawAssignment> for Assignment {
    fn from(raw: RawAssignment) -> Self {
        Self {
            assignment_type: raw.assignment_type,
            config: raw.config.0,
            max_points: raw.max_points,
            is_bonus: raw.is_bonus,
            settings: SubmissionSettings {
                due_at: raw.due_at,
                on_deadline: raw.on_deadline,
                accept_late: raw.accept_late,
                late_until: raw.late_until,
                max_attempts: raw.max_attempts,
            },
            class_on: raw.class_on,
        }
    }
}

/// Adds the assignment row of an item of kind `assignment`. The database refuses any other item.
pub async fn insert_assignment(
    conn: &mut PgConnection,
    item_id: Uuid,
    assignment: &Assignment,
) -> Result<Assignment, sqlx::Error> {
    let settings = &assignment.settings;
    let raw = sqlx::query_as!(
        RawAssignment,
        r#"WITH inserted AS (
               INSERT INTO content.assignments
                   (item_id, config, max_points, is_bonus,
                    due_at, on_deadline, accept_late, late_until, max_attempts, class_on)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
               RETURNING *)
           SELECT i.type AS "assignment_type!: activity::GradedKind", a.config AS "config!: Body",
                  a.max_points AS "max_points!: MaxPoints", a.is_bonus AS "is_bonus!",
                  a.due_at, a.on_deadline AS "on_deadline: OnDeadline", a.accept_late,
                  a.late_until, a.max_attempts, a.class_on
           FROM inserted a
           JOIN content.items i ON i.id = a.item_id"#,
        item_id,
        Json(&assignment.config) as Json<&Map<String, Value>>,
        assignment.max_points.value(),
        assignment.is_bonus,
        settings.due_at,
        settings.on_deadline.map(OnDeadline::as_str),
        settings.accept_late,
        settings.late_until,
        settings.max_attempts,
        assignment.class_on
    )
    .fetch_one(conn)
    .await?;
    Ok(raw.into())
}

pub async fn find_assignment(
    conn: &mut PgConnection,
    item_id: Uuid,
) -> Result<Option<Assignment>, sqlx::Error> {
    let raw = sqlx::query_as!(
        RawAssignment,
        r#"SELECT i.type AS "assignment_type: activity::GradedKind", a.config AS "config: Body",
                  a.max_points AS "max_points: MaxPoints", a.is_bonus,
                  a.due_at, a.on_deadline AS "on_deadline: OnDeadline", a.accept_late,
                  a.late_until, a.max_attempts, a.class_on
           FROM content.assignments a
           JOIN content.items i ON i.id = a.item_id
           WHERE a.item_id = $1"#,
        item_id
    )
    .fetch_optional(conn)
    .await?;
    Ok(raw.map(Assignment::from))
}

/// The assignment row, locked `FOR UPDATE` until the transaction ends. A grade write and a
/// submission write hold the same row `FOR SHARE`, so this waits for them (and they for us), and
/// the checks that come in a later statement see everything they committed (ADR-0028,
/// ADR-0035). It returns the row as it is after the wait. `None` when the item is not an
/// assignment or is gone.
pub async fn lock_assignment(
    conn: &mut PgConnection,
    item_id: Uuid,
) -> Result<Option<Assignment>, sqlx::Error> {
    let raw = sqlx::query_as!(
        RawAssignment,
        r#"SELECT i.type AS "assignment_type: activity::GradedKind", a.config AS "config: Body",
                  a.max_points AS "max_points: MaxPoints", a.is_bonus,
                  a.due_at, a.on_deadline AS "on_deadline: OnDeadline", a.accept_late,
                  a.late_until, a.max_attempts, a.class_on
           FROM content.assignments a
           JOIN content.items i ON i.id = a.item_id
           WHERE a.item_id = $1
           FOR UPDATE OF a"#,
        item_id
    )
    .fetch_optional(conn)
    .await?;
    Ok(raw.map(Assignment::from))
}

/// Like [`lock_assignment`], but `FOR SHARE`: several holders at once, and a writer of the row
/// waits for all of them. It locks `content.assignments` alone (`FOR SHARE OF a`): a statement
/// that had to wait re-reads only the locked row, so what it returns is what the last writer
/// committed. The type comes from the item, which never changes.
pub async fn lock_assignment_shared(
    conn: &mut PgConnection,
    item_id: Uuid,
) -> Result<Option<Assignment>, sqlx::Error> {
    let raw = sqlx::query_as!(
        RawAssignment,
        r#"SELECT i.type AS "assignment_type: activity::GradedKind", a.config AS "config: Body",
                  a.max_points AS "max_points: MaxPoints", a.is_bonus,
                  a.due_at, a.on_deadline AS "on_deadline: OnDeadline", a.accept_late,
                  a.late_until, a.max_attempts, a.class_on
           FROM content.assignments a
           JOIN content.items i ON i.id = a.item_id
           WHERE a.item_id = $1
           FOR SHARE OF a"#,
        item_id
    )
    .fetch_optional(conn)
    .await?;
    Ok(raw.map(Assignment::from))
}

/// Locks every assignment of a module and of its sub-modules `FOR UPDATE`, in id order so that
/// two deletes never wait for each other in a circle. Returns their ids.
pub async fn lock_assignments_below(
    conn: &mut PgConnection,
    module_id: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT a.item_id FROM content.assignments a
         JOIN content.items i ON i.id = a.item_id
         JOIN content.modules m ON m.id = i.module_id
         WHERE m.id = $1 OR m.parent_id = $1
         ORDER BY a.item_id
         FOR UPDATE OF a",
        module_id
    )
    .fetch_all(conn)
    .await
}

/// Locks every assignment of a course `FOR UPDATE`, in id order (see [`lock_assignments_below`]).
/// Returns their ids.
pub async fn lock_assignments_of_course(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT a.item_id FROM content.assignments a
         JOIN content.items i ON i.id = a.item_id
         WHERE i.course_id = $1
         ORDER BY a.item_id
         FOR UPDATE OF a",
        course_id
    )
    .fetch_all(conn)
    .await
}

/// What the course header shows about the content: the sum of the regular assignments' points
/// (bonus ones are extra and left out), how many there are, and when anything last changed. With
/// `open_at`, only what a student may see at that moment counts (the rule of [`tree`]).
pub async fn course_summary(
    conn: &mut PgConnection,
    course_id: Uuid,
    open_at: Option<DateTime<Utc>>,
) -> Result<(Decimal, i64, Option<DateTime<Utc>>), sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT COALESCE(sum(a.max_points) FILTER (WHERE NOT a.is_bonus), 0) AS "total!",
                  count(a.item_id) FILTER (WHERE NOT a.is_bonus) AS "graded!",
                  (SELECT max(updated_at) FROM (
                       SELECT updated_at FROM content.modules WHERE course_id = $1
                       UNION ALL
                       SELECT updated_at FROM content.items WHERE course_id = $1) changes)
                      AS changed
           FROM content.items i
           JOIN content.assignments a ON a.item_id = i.id
           JOIN content.modules m ON m.id = i.module_id
           LEFT JOIN content.modules p ON p.id = m.parent_id
           WHERE i.course_id = $1
             AND ($2::timestamptz IS NULL
                  OR (i.status = 'published' AND (i.publish_at IS NULL OR i.publish_at <= $2)
                      AND m.status = 'published' AND (m.publish_at IS NULL OR m.publish_at <= $2)
                      AND (p.id IS NULL
                           OR (p.status = 'published'
                               AND (p.publish_at IS NULL OR p.publish_at <= $2)))))"#,
        course_id,
        open_at
    )
    .fetch_one(conn)
    .await?;
    Ok((row.total, row.graded, row.changed))
}

/// Copies the whole tree of `from` into `to` (ADR-0048): modules, sub-modules, items and
/// assignments, all as drafts. One statement gives every module and item a new id, so a failure
/// leaves nothing half copied. The access rules are copied and point at the copies (ADR-0092).
/// What is not copied: publication (`publish_at`), deadlines, the late rule and anything a student
/// or a grader produced.
pub async fn copy_course(
    conn: &mut PgConnection,
    from: Uuid,
    to: Uuid,
) -> Result<CopiedIds, sqlx::Error> {
    // The new ids are drawn first, so the caller gets the map the copy used (the gradebook's groups
    // refer to modules and assignments by id).
    let modules = sqlx::query!(
        r#"SELECT id AS "old_id!", uuidv7() AS "new_id!" FROM content.modules WHERE course_id = $1"#,
        from
    )
    .fetch_all(&mut *conn)
    .await?;
    let items = sqlx::query!(
        r#"SELECT id AS "old_id!", uuidv7() AS "new_id!" FROM content.items WHERE course_id = $1"#,
        from
    )
    .fetch_all(&mut *conn)
    .await?;
    let ids = CopiedIds {
        modules: modules.iter().map(|r| (r.old_id, r.new_id)).collect(),
        items: items.iter().map(|r| (r.old_id, r.new_id)).collect(),
    };
    let (module_old, module_new): (Vec<Uuid>, Vec<Uuid>) = ids.modules.iter().copied().unzip();
    let (item_old, item_new): (Vec<Uuid>, Vec<Uuid>) = ids.items.iter().copied().unzip();
    sqlx::query!(
        "WITH module_map AS (
             SELECT * FROM unnest($2::uuid[], $3::uuid[]) AS t (old_id, new_id)),
         item_map AS (
             SELECT * FROM unnest($4::uuid[], $5::uuid[]) AS t (old_id, new_id)),
         new_modules AS (
             INSERT INTO content.modules (id, course_id, parent_id, position, title, status)
             SELECT mm.new_id, $1, pm.new_id, m.position, m.title, 'draft'
             FROM content.modules m
             JOIN module_map mm ON mm.old_id = m.id
             LEFT JOIN module_map pm ON pm.old_id = m.parent_id
             RETURNING id),
         new_items AS (
             INSERT INTO content.items
                 (id, module_id, course_id, position, kind, type, title, body, status,
                  completion_policy, completion_min_score)
             SELECT im.new_id, mm.new_id, $1, i.position, i.kind, i.type, i.title, i.body, 'draft',
                    i.completion_policy, i.completion_min_score
             FROM content.items i
             JOIN item_map im ON im.old_id = i.id
             JOIN module_map mm ON mm.old_id = i.module_id
             RETURNING id),
         new_files AS (
             INSERT INTO content.item_files (item_id, file_id, published)
             SELECT im.new_id, f.file_id, false
             FROM content.item_files f
             JOIN item_map im ON im.old_id = f.item_id
             WHERE NOT f.published
             RETURNING item_id),
         new_conditions AS (
             INSERT INTO content.access_conditions
                 (id, course_id, item_id, module_id, position, kind, target_item_id,
                  target_module_id, points)
             SELECT uuidv7(), $1, owner_item.new_id, owner_module.new_id, c.position, c.kind,
                    target_item.new_id, target_module.new_id, c.points
             FROM content.access_conditions c
             LEFT JOIN item_map owner_item ON owner_item.old_id = c.item_id
             LEFT JOIN module_map owner_module ON owner_module.old_id = c.module_id
             LEFT JOIN item_map target_item ON target_item.old_id = c.target_item_id
             LEFT JOIN module_map target_module ON target_module.old_id = c.target_module_id
             WHERE c.course_id = $6
             RETURNING id)
         INSERT INTO content.assignments (item_id, config, max_points, is_bonus, max_attempts)
         SELECT im.new_id, a.config, a.max_points, a.is_bonus, a.max_attempts
         FROM content.assignments a
         JOIN item_map im ON im.old_id = a.item_id",
        to,
        &module_old,
        &module_new,
        &item_old,
        &item_new,
        from
    )
    .execute(conn)
    .await?;
    Ok(ids)
}

/// What a copy of a course gave each module and item: `(old id, new id)`.
#[derive(Debug, Clone, Default)]
pub struct CopiedIds {
    pub modules: Vec<(Uuid, Uuid)>,
    pub items: Vec<(Uuid, Uuid)>,
}

/// Each field is kept when `None`. `settings` replaces all five settings together: the caller has
/// resolved them against the locked row.
pub async fn update_assignment(
    conn: &mut PgConnection,
    item_id: Uuid,
    config: Option<&Map<String, Value>>,
    max_points: Option<MaxPoints>,
    is_bonus: Option<bool>,
    settings: Option<SubmissionSettings>,
    class_on: Option<Option<NaiveDate>>,
) -> Result<Option<Assignment>, sqlx::Error> {
    let new = settings.unwrap_or_default();
    let raw = sqlx::query_as!(
        RawAssignment,
        r#"WITH updated AS (
               UPDATE content.assignments
               SET config = COALESCE($2::jsonb, config),
                   max_points = COALESCE($3::numeric, max_points),
                   is_bonus = COALESCE($4::boolean, is_bonus),
                   due_at = CASE WHEN $5 THEN $6::timestamptz ELSE due_at END,
                   on_deadline = CASE WHEN $5 THEN $7::text ELSE on_deadline END,
                   accept_late = CASE WHEN $5 THEN $8::boolean ELSE accept_late END,
                   late_until = CASE WHEN $5 THEN $9::timestamptz ELSE late_until END,
                   max_attempts = CASE WHEN $5 THEN $10::integer ELSE max_attempts END,
                   class_on = CASE WHEN $11 THEN $12::date ELSE class_on END,
                   updated_at = now()
               WHERE item_id = $1
               RETURNING *)
           SELECT i.type AS "assignment_type!: activity::GradedKind", a.config AS "config!: Body",
                  a.max_points AS "max_points!: MaxPoints", a.is_bonus AS "is_bonus!",
                  a.due_at, a.on_deadline AS "on_deadline: OnDeadline", a.accept_late,
                  a.late_until, a.max_attempts, a.class_on
           FROM updated a
           JOIN content.items i ON i.id = a.item_id"#,
        item_id,
        config.map(Json) as Option<Json<&Map<String, Value>>>,
        max_points.map(MaxPoints::value),
        is_bonus,
        settings.is_some(),
        new.due_at,
        new.on_deadline.map(OnDeadline::as_str),
        new.accept_late,
        new.late_until,
        new.max_attempts,
        class_on.is_some(),
        class_on.flatten()
    )
    .fetch_optional(conn)
    .await?;
    Ok(raw.map(Assignment::from))
}

// ---------------------------------------------------------------------------------------------
// Per-item facts (ADR-0049). Read models: they join the tables of `assessment`, `gradebook` and
// `teaching` and write nothing.
// ---------------------------------------------------------------------------------------------

/// The body of every item of the course that is not an assignment, with its type: the working one
/// for staff, the published one for students. An item students cannot read yet has no published
/// body and is left out. The type decides whether there is a text to read (`reading_minutes`).
pub async fn resource_bodies(
    conn: &mut PgConnection,
    course_id: Uuid,
    working_copy: bool,
) -> Result<Vec<(Uuid, Kind, Map<String, Value>)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT id, type AS "item_type: activity::Kind",
                  CASE WHEN $2 THEN body ELSE published_body END AS "body?: Body"
           FROM content.items WHERE course_id = $1 AND kind = 'resource'"#,
        course_id,
        working_copy
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| Some((row.id, row.item_type, row.body?.0)))
        .collect())
}

/// The types the items of every course are stored with, and how many items each has.
pub async fn stored_types(conn: &mut PgConnection) -> Result<Vec<(String, i64)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT type AS "id!", count(*) AS "items!" FROM content.items GROUP BY type ORDER BY type"#
    )
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r.items)).collect())
}

/// The class days of the course's in-class assignments.
pub async fn class_days(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<Vec<(Uuid, NaiveDate)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT a.item_id, a.class_on AS "class_on!" FROM content.assignments a
           JOIN content.items i ON i.id = a.item_id
           WHERE i.course_id = $1 AND a.class_on IS NOT NULL"#,
        course_id
    )
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(|r| (r.item_id, r.class_on)).collect())
}

/// Published items whose working copy differs from what students read.
pub async fn edited_items(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM content.items
         WHERE course_id = $1 AND status = 'published'
           AND (title IS DISTINCT FROM published_title OR body IS DISTINCT FROM published_body)",
        course_id
    )
    .fetch_all(conn)
    .await
}

/// An item that matched a search (ADR-0052).
pub struct ItemHit {
    pub id: Uuid,
    pub course_id: Uuid,
    pub kind: ItemKind,
    pub title: String,
    pub body: Json<Map<String, Value>>,
    pub status: ItemStatus,
    pub due_at: Option<DateTime<Utc>>,
    pub title_match: bool,
    pub item_type: Kind,
}

/// Items of the courses whose title or body text contains `pattern` (a `LIKE` pattern with the
/// user's text escaped). Staff read the working copy and every status; a student the published
/// copy of what students can open at `now`. Title matches come first.
///
/// ponytail: a scan of the bodies of the caller's courses; add a trigram or full-text index on the
/// text of the bodies when a search becomes slow.
pub async fn search_items(
    conn: &mut PgConnection,
    course_ids: &[Uuid],
    staff: bool,
    pattern: &str,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<ItemHit>, sqlx::Error> {
    sqlx::query_as!(
        ItemHit,
        r#"SELECT i.id, i.course_id, i.kind AS "kind: ItemKind",
                  CASE WHEN $2 THEN i.title ELSE i.published_title END AS "title!",
                  CASE WHEN $2 THEN i.body ELSE i.published_body END AS "body!: Json<Map<String, Value>>",
                  i.status AS "status: ItemStatus", a.due_at,
                  (CASE WHEN $2 THEN i.title ELSE i.published_title END) ILIKE $3 AS "title_match!",
                  i.type AS "item_type: activity::Kind"
           FROM content.items i
           JOIN content.modules m ON m.id = i.module_id
           LEFT JOIN content.modules p ON p.id = m.parent_id
           LEFT JOIN content.assignments a ON a.item_id = i.id
           WHERE i.course_id = ANY($1)
             AND ($2
                  OR (i.status = 'published' AND (i.publish_at IS NULL OR i.publish_at <= $4)
                      AND m.status = 'published' AND (m.publish_at IS NULL OR m.publish_at <= $4)
                      AND (p.id IS NULL
                           OR (p.status = 'published'
                               AND (p.publish_at IS NULL OR p.publish_at <= $4)))))
             AND ((CASE WHEN $2 THEN i.title ELSE i.published_title END) ILIKE $3
                  OR jsonb_path_query_array(CASE WHEN $2 THEN i.body ELSE i.published_body END,
                                            '$.**.text')::text ILIKE $3)
           ORDER BY 8 DESC, i.updated_at DESC, i.id
           LIMIT $5"#,
        course_ids,
        staff,
        pattern,
        now,
        limit
    )
    .fetch_all(conn)
    .await
}

/// The assignments of the courses that students can open at `now`: the item, its module and its
/// parent are published and released. The title is the published one (ADR-0049).
pub async fn open_assignments(
    conn: &mut PgConnection,
    course_ids: &[Uuid],
    now: DateTime<Utc>,
) -> Result<Vec<OpenAssignment>, sqlx::Error> {
    sqlx::query_as!(
        OpenAssignment,
        r#"SELECT a.item_id AS assignment_id, i.course_id, i.published_title AS "title!",
                  i.type AS "assignment_type: activity::GradedKind", a.due_at, a.class_on,
                  a.max_points AS "max_points: MaxPoints"
           FROM content.assignments a
           JOIN content.items i ON i.id = a.item_id
           JOIN content.modules m ON m.id = i.module_id
           LEFT JOIN content.modules p ON p.id = m.parent_id
           WHERE i.course_id = ANY($1)
             AND i.status = 'published' AND (i.publish_at IS NULL OR i.publish_at <= $2)
             AND m.status = 'published' AND (m.publish_at IS NULL OR m.publish_at <= $2)
             AND (p.id IS NULL
                  OR (p.status = 'published' AND (p.publish_at IS NULL OR p.publish_at <= $2)))
           ORDER BY i.course_id, a.due_at NULLS LAST, i.id"#,
        course_ids,
        now
    )
    .fetch_all(conn)
    .await
}

/// What each of the courses holds. A course with no content counts zero.
pub async fn template_counts(
    conn: &mut PgConnection,
    course_ids: &[Uuid],
) -> Result<Vec<TemplateCounts>, sqlx::Error> {
    sqlx::query_as!(
        TemplateCounts,
        r#"SELECT c AS "course_id!",
                  (SELECT count(*) FROM content.modules WHERE course_id = c) AS "sections!",
                  (SELECT count(*) FROM content.items
                    WHERE course_id = c AND kind = 'resource') AS "lectures!",
                  (SELECT count(*) FROM content.items
                    WHERE course_id = c AND kind = 'assignment') AS "assignments!"
           FROM unnest($1::uuid[]) AS c"#,
        course_ids
    )
    .fetch_all(conn)
    .await
}

/// Items that are drafts inside published modules, newest change first.
pub async fn draft_items(
    conn: &mut PgConnection,
    course_ids: &[Uuid],
) -> Result<Vec<DraftItem>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT i.course_id, i.title
           FROM content.items i
           JOIN content.modules m ON m.id = i.module_id
           LEFT JOIN content.modules p ON p.id = m.parent_id
           WHERE i.course_id = ANY($1) AND i.status = 'draft' AND m.status = 'published'
             AND (p.id IS NULL OR p.status = 'published')
           ORDER BY i.updated_at DESC, i.id"#,
        course_ids
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| DraftItem {
            course_id: row.course_id,
            title: row.title,
        })
        .collect())
}

/// The earliest deadline from `now` on, per course, of any assignment.
pub async fn next_deadlines(
    conn: &mut PgConnection,
    course_ids: &[Uuid],
    now: DateTime<Utc>,
) -> Result<Vec<NextDeadline>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT DISTINCT ON (i.course_id) i.course_id, a.item_id AS assignment_id,
                  i.title, a.due_at AS "due_at!"
           FROM content.assignments a
           JOIN content.items i ON i.id = a.item_id
           WHERE i.course_id = ANY($1) AND a.due_at >= $2
           ORDER BY i.course_id, a.due_at"#,
        course_ids,
        now
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| NextDeadline {
            course_id: row.course_id,
            assignment_id: row.assignment_id,
            title: row.title,
            due_at: row.due_at,
        })
        .collect())
}

/// Makes `ids` exactly the files the working (`published = false`) or the published copy of the
/// item names (ADR-0069). The caller is the service that writes the body, in the same transaction.
pub async fn replace_item_files(
    conn: &mut PgConnection,
    item_id: Uuid,
    published: bool,
    ids: &[Uuid],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM content.item_files WHERE item_id = $1 AND published = $2",
        item_id,
        published
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO content.item_files (item_id, file_id, published)
         SELECT $1, file_id, $2 FROM unnest($3::uuid[]) AS file_id
         ON CONFLICT DO NOTHING",
        item_id,
        published,
        ids
    )
    .execute(conn)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Access rules and completion (ADR-0092)
// ---------------------------------------------------------------------------------------------

/// The rules of a course: the conditions of every module and item that has any, each node's in the
/// order the teacher gave them.
pub async fn rules_of_course(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<Rules, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT item_id, module_id, kind, target_item_id, target_module_id,
                  points AS "points: Decimal"
           FROM content.access_conditions
           WHERE course_id = $1
           ORDER BY position, id"#,
        course_id
    )
    .fetch_all(conn)
    .await?;
    let mut rules = Rules::new();
    for row in rows {
        // The CHECK constraints allow no other shape; a row that breaks them is not skipped,
        // because a lost condition would open what it locked.
        let corrupt = || sqlx::Error::Decode("an access condition breaks its constraints".into());
        let owner = match (row.item_id, row.module_id) {
            (Some(item), None) => Node::Item(item),
            (None, Some(module)) => Node::Module(module),
            _ => return Err(corrupt()),
        };
        let target = match (row.target_item_id, row.target_module_id) {
            (Some(item), None) => Node::Item(item),
            (None, Some(module)) => Node::Module(module),
            _ => return Err(corrupt()),
        };
        let condition = match (row.kind.as_str(), target, row.points) {
            ("completed", target, None) => Condition::Completed(target),
            ("score_at_least", Node::Item(assignment), Some(points)) => {
                Condition::ScoreAtLeast { assignment, points }
            }
            _ => return Err(corrupt()),
        };
        rules.entry(owner).or_default().push(condition);
    }
    Ok(rules)
}

/// Whether any module or item of the course has a rule. The cheap question that lets a course
/// without rules skip everything else.
pub async fn course_has_rules(
    conn: &mut PgConnection,
    course_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM content.access_conditions WHERE course_id = $1) AS "has!""#,
        course_id
    )
    .fetch_one(conn)
    .await
}

/// Serializes the writers of a course's rules until the transaction ends. A cycle is a property of
/// all the rules together, so two teachers who each add an acceptable rule could close one between
/// them; the second waits here and then checks against the first's rule.
pub async fn lock_rules(conn: &mut PgConnection, course_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('rules:' || $1::text, 0))",
        course_id.to_string()
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Makes `conditions` the rule of `owner`, in that order; none removes the rule.
pub async fn replace_rule(
    conn: &mut PgConnection,
    course_id: Uuid,
    owner: Node,
    conditions: &[Condition],
) -> Result<(), sqlx::Error> {
    let (item_id, module_id) = match owner {
        Node::Item(item) => (Some(item), None),
        Node::Module(module) => (None, Some(module)),
    };
    sqlx::query!(
        "DELETE FROM content.access_conditions
         WHERE item_id IS NOT DISTINCT FROM $1 AND module_id IS NOT DISTINCT FROM $2",
        item_id,
        module_id
    )
    .execute(&mut *conn)
    .await?;
    for (index, condition) in conditions.iter().enumerate() {
        let (kind, target, points) = match condition {
            Condition::Completed(target) => ("completed", *target, None),
            Condition::ScoreAtLeast { assignment, points } => {
                ("score_at_least", Node::Item(*assignment), Some(*points))
            }
        };
        let (target_item, target_module) = match target {
            Node::Item(item) => (Some(item), None),
            Node::Module(module) => (None, Some(module)),
        };
        sqlx::query!(
            "INSERT INTO content.access_conditions
                 (id, course_id, item_id, module_id, position, kind, target_item_id,
                  target_module_id, points)
             VALUES (uuidv7(), $1, $2, $3, $4, $5, $6, $7, $8)",
            course_id,
            item_id,
            module_id,
            i32::try_from(index + 1).unwrap_or(i32::MAX),
            kind,
            target_item,
            target_module,
            points
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Whether any access rule in the course requires `Completed(Item(item_id))`.
pub async fn has_completed_rule_for_item(
    conn: &mut PgConnection,
    item_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM content.access_conditions
               WHERE kind = 'completed' AND target_item_id = $1
           ) AS "exists!""#,
        item_id
    )
    .fetch_one(conn)
    .await
}

/// What the student has done in the course, from the facts `content` keeps (ADR-0093, ADR-0099).
/// An item is done when its stored completion policy is met by the row. The published scores are
/// the ones the rows hold.
pub async fn facts(
    conn: &mut PgConnection,
    course_id: Uuid,
    student_id: Uuid,
) -> Result<Facts, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT f.item_id, f.submitted_at, f.published_score AS "score: Decimal", f.marked_at,
                  i.completion_policy, i.completion_min_score
           FROM content.facts f
           JOIN content.items i ON i.id = f.item_id
           WHERE i.course_id = $1 AND f.student_id = $2"#,
        course_id,
        student_id
    )
    .fetch_all(conn)
    .await?;
    let mut done_items = std::collections::HashSet::with_capacity(rows.len());
    for row in &rows {
        let policy = decode_completion_policy(&row.completion_policy, row.completion_min_score)?;
        let progress = activity::Progress {
            submitted: row.submitted_at.is_some(),
            graded: row.score.is_some(),
            marked: row.marked_at.is_some(),
            published_score: row.score,
        };
        if policy.is_met(progress) {
            done_items.insert(row.item_id);
        }
    }
    Ok(Facts {
        done_items,
        scores: rows
            .into_iter()
            .filter_map(|row| row.score.map(|score| (row.item_id, score)))
            .collect(),
    })
}

/// Records that the student marked the item done. Marking it again keeps the first time.
pub async fn mark_done(
    conn: &mut PgConnection,
    item_id: Uuid,
    student_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO content.facts (item_id, student_id, marked_at) VALUES ($1, $2, now())
         ON CONFLICT (item_id, student_id)
         DO UPDATE SET marked_at = COALESCE(content.facts.marked_at, EXCLUDED.marked_at)",
        item_id,
        student_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Takes the student's mark off the item; a row that held nothing else (and was never announced)
/// goes with it. With no mark it does nothing.
pub async fn unmark_done(
    conn: &mut PgConnection,
    item_id: Uuid,
    student_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM content.facts f
         USING content.items i
         WHERE i.id = f.item_id
           AND f.item_id = $1
           AND f.student_id = $2
           AND f.submitted_at IS NULL
           AND f.published_score IS NULL
           AND f.completed_announced_at IS NULL
           AND (f.completed_at IS NULL OR i.completion_policy = 'marked')",
        item_id,
        student_id
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "UPDATE content.facts f
         SET marked_at = NULL,
             completed_at = CASE WHEN i.completion_policy = 'marked' THEN NULL ELSE f.completed_at END
         FROM content.items i
         WHERE i.id = f.item_id
           AND f.item_id = $1
           AND f.student_id = $2",
        item_id,
        student_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Holds the facts of the scope for the rest of the transaction. One pair takes an advisory lock
/// of its own, so two transactions that change the same student on the same item run one after
/// the other and the second reads what the first committed; a course or everything takes the
/// table, because a rebuild must not meet a writer half way.
pub async fn lock_facts(conn: &mut PgConnection, scope: &FactScope) -> Result<(), sqlx::Error> {
    match scope {
        FactScope::Pair {
            item_id,
            student_id,
        } => {
            sqlx::query!(
                "SELECT pg_advisory_xact_lock(hashtextextended('facts:' || $1::text || ':' || $2::text, 0))",
                item_id.to_string(),
                student_id.to_string()
            )
            .execute(conn)
            .await?;
        }
        FactScope::Course(_) | FactScope::All => {
            sqlx::query!("LOCK TABLE content.facts IN SHARE ROW EXCLUSIVE MODE")
                .execute(conn)
                .await?;
        }
    }
    Ok(())
}

/// Forgets what the sources said inside the scope. A row with no mark, completion, or announcement
/// is deleted; otherwise only the source columns are cleared so monotonic announcement history is
/// preserved.
pub async fn clear_source_facts(
    conn: &mut PgConnection,
    scope: &FactScope,
) -> Result<(), sqlx::Error> {
    let (item, student, course) = scope.filters();
    sqlx::query!(
        "DELETE FROM content.facts
         WHERE marked_at IS NULL
           AND completed_at IS NULL
           AND completed_announced_at IS NULL
           AND ($1::uuid IS NULL OR item_id = $1) AND ($2::uuid IS NULL OR student_id = $2)
           AND ($3::uuid IS NULL OR item_id IN (SELECT id FROM content.items WHERE course_id = $3))",
        item,
        student,
        course
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "UPDATE content.facts SET submitted_at = NULL, published_score = NULL
         WHERE ($1::uuid IS NULL OR item_id = $1) AND ($2::uuid IS NULL OR student_id = $2)
           AND ($3::uuid IS NULL OR item_id IN (SELECT id FROM content.items WHERE course_id = $3))",
        item,
        student,
        course
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// How many facts one statement writes: a rebuild of a large installation is many statements, not
/// one parameter of hundreds of megabytes.
const FACTS_PER_STATEMENT: usize = 5_000;

/// Writes the source facts, which hold at least one of the two values. An item that is gone is
/// skipped: its facts went with it.
pub async fn upsert_source_facts(
    conn: &mut PgConnection,
    rows: &[SourceFact],
) -> Result<(), sqlx::Error> {
    for chunk in rows.chunks(FACTS_PER_STATEMENT) {
        let records = Value::Array(
            chunk
                .iter()
                .map(|row| {
                    serde_json::json!({
                        "item_id": row.item_id,
                        "student_id": row.student_id,
                        "submitted_at": row.submitted_at.map(|at| at.to_rfc3339()),
                        "published_score": row.published_score.map(|score| score.to_string()),
                    })
                })
                .collect(),
        );
        sqlx::query!(
            "INSERT INTO content.facts (item_id, student_id, submitted_at, published_score)
             SELECT r.item_id, r.student_id, r.submitted_at::timestamptz, r.published_score::numeric
             FROM jsonb_to_recordset($1::jsonb)
                  AS r(item_id uuid, student_id uuid, submitted_at text, published_score text)
             WHERE EXISTS (SELECT 1 FROM content.items i WHERE i.id = r.item_id)
             ON CONFLICT (item_id, student_id) DO UPDATE
                SET submitted_at = EXCLUDED.submitted_at,
                    published_score = EXCLUDED.published_score",
            records
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Outcome of evaluating one `(item_id, student_id)` pair's completion state in SQL.
pub struct CompletionEvaluation {
    pub course_id: Uuid,
    pub completed: bool,
    pub newly_announced: bool,
}

/// Whether students can currently open `item_id`: regular published course, and the item, its
/// module, and any parent module are published with `publish_at IS NULL OR publish_at <= now()`.
pub async fn is_item_visible_to_students(
    conn: &mut PgConnection,
    item_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1
               FROM content.items i
               JOIN content.modules m ON m.id = i.module_id
               LEFT JOIN content.modules p ON p.id = m.parent_id
               JOIN teaching.course_list c ON c.id = i.course_id
               WHERE i.id = $1
                 AND c.kind = 'regular' AND c.status = 'published'
                 AND i.status = 'published' AND (i.publish_at IS NULL OR i.publish_at <= now())
                 AND m.status = 'published' AND (m.publish_at IS NULL OR m.publish_at <= now())
                 AND (p.id IS NULL
                      OR (p.status = 'published' AND (p.publish_at IS NULL OR p.publish_at <= now())))
           ) AS "visible!""#,
        item_id
    )
    .fetch_one(conn)
    .await
}

/// Evaluates `item_id` completion for `student_id` from the stored policy and fact row, updating
/// `completed_at` and `completed_announced_at` (and deleting an empty unmet row). Returns `None`
/// when `item_id` does not exist.
pub async fn evaluate_item_completion(
    conn: &mut PgConnection,
    item_id: Uuid,
    student_id: Uuid,
) -> Result<Option<CompletionEvaluation>, sqlx::Error> {
    let Some(row) = sqlx::query!(
        r#"SELECT i.course_id, i.completion_policy, i.completion_min_score,
                  f.submitted_at, f.published_score AS "published_score: Decimal", f.marked_at,
                  f.completed_at, f.completed_announced_at,
                  (f.item_id IS NOT NULL) AS "has_fact!",
                  EXISTS (
                      SELECT 1 FROM teaching.effective_members m
                      WHERE m.course_id = i.course_id
                        AND m.user_id = $2
                        AND m.role = 'student'
                  ) AS "active_student!"
           FROM content.items i
           LEFT JOIN content.facts f ON f.item_id = i.id AND f.student_id = $2
           WHERE i.id = $1"#,
        item_id,
        student_id
    )
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(None);
    };

    let policy = decode_completion_policy(&row.completion_policy, row.completion_min_score)?;
    let progress = activity::Progress {
        submitted: row.submitted_at.is_some(),
        graded: row.published_score.is_some(),
        marked: row.marked_at.is_some(),
        published_score: row.published_score,
    };
    let now_met = policy.is_met(progress);

    if now_met {
        let should_announce = if row.completed_announced_at.is_none() && row.active_student {
            is_item_visible_to_students(&mut *conn, item_id).await?
        } else {
            false
        };
        if row.completed_at.is_none() || should_announce {
            sqlx::query!(
                "INSERT INTO content.facts (item_id, student_id, completed_at, completed_announced_at)
                 VALUES ($1, $2, now(), CASE WHEN $3::boolean THEN now() ELSE NULL::timestamptz END)
                 ON CONFLICT (item_id, student_id) DO UPDATE
                 SET completed_at = COALESCE(content.facts.completed_at, now()),
                     completed_announced_at = CASE
                         WHEN content.facts.completed_announced_at IS NULL AND $3::boolean THEN now()
                         ELSE content.facts.completed_announced_at
                     END",
                item_id,
                student_id,
                should_announce
            )
            .execute(&mut *conn)
            .await?;
        }
        return Ok(Some(CompletionEvaluation {
            course_id: row.course_id,
            completed: true,
            newly_announced: should_announce,
        }));
    }

    if row.has_fact {
        let all_other_null = row.submitted_at.is_none()
            && row.published_score.is_none()
            && row.marked_at.is_none()
            && row.completed_announced_at.is_none();
        if all_other_null {
            sqlx::query!(
                "DELETE FROM content.facts
                 WHERE item_id = $1 AND student_id = $2
                   AND submitted_at IS NULL
                   AND published_score IS NULL
                   AND marked_at IS NULL
                   AND completed_announced_at IS NULL",
                item_id,
                student_id
            )
            .execute(&mut *conn)
            .await?;
        } else if row.completed_at.is_some() {
            sqlx::query!(
                "UPDATE content.facts
                 SET completed_at = NULL
                 WHERE item_id = $1 AND student_id = $2",
                item_id,
                student_id
            )
            .execute(&mut *conn)
            .await?;
        }
    }

    Ok(Some(CompletionEvaluation {
        course_id: row.course_id,
        completed: false,
        newly_announced: false,
    }))
}

/// Recomputes `completed_at` for every fact row in `scope` and silently stamps
/// `completed_announced_at = COALESCE(completed_announced_at, completed_at, now())` only when the
/// item is visible to students in a regular published course and the user is an active student,
/// without emitting events. Unmet rows whose 5 nullable columns are all `NULL` are deleted to obey
/// `facts_check`.
pub async fn rebuild_item_completions(
    conn: &mut PgConnection,
    scope: &FactScope,
) -> Result<(), sqlx::Error> {
    let (item, student, course) = scope.filters();
    sqlx::query!(
        "WITH evaluated AS (
             SELECT f.item_id, f.student_id,
                    (f.submitted_at IS NULL
                     AND f.published_score IS NULL
                     AND f.marked_at IS NULL
                     AND f.completed_announced_at IS NULL) AS empty_without_completed,
                    ((i.completion_policy = 'marked' AND f.marked_at IS NOT NULL)
                     OR (i.completion_policy = 'submitted'
                         AND (f.submitted_at IS NOT NULL OR f.published_score IS NOT NULL))
                     OR (i.completion_policy = 'graded' AND f.published_score IS NOT NULL)
                     OR (i.completion_policy = 'score_at_least'
                         AND f.published_score IS NOT NULL
                         AND f.published_score >= i.completion_min_score)) AS now_met,
                    (c.kind = 'regular'
                     AND c.status = 'published'
                     AND i.status = 'published' AND (i.publish_at IS NULL OR i.publish_at <= now())
                     AND m.status = 'published' AND (m.publish_at IS NULL OR m.publish_at <= now())
                     AND (p.id IS NULL
                          OR (p.status = 'published' AND (p.publish_at IS NULL OR p.publish_at <= now())))
                     AND EXISTS (
                         SELECT 1 FROM teaching.effective_members em
                         WHERE em.course_id = i.course_id
                           AND em.user_id = f.student_id
                           AND em.role = 'student'
                     )) AS announce_eligible
             FROM content.facts f
             JOIN content.items i ON i.id = f.item_id
             JOIN content.modules m ON m.id = i.module_id
             LEFT JOIN content.modules p ON p.id = m.parent_id
             JOIN teaching.course_list c ON c.id = i.course_id
             WHERE ($1::uuid IS NULL OR f.item_id = $1)
               AND ($2::uuid IS NULL OR f.student_id = $2)
               AND ($3::uuid IS NULL OR i.course_id = $3)
         ),
         deleted AS (
             DELETE FROM content.facts f
             USING evaluated e
             WHERE f.item_id = e.item_id AND f.student_id = e.student_id
               AND NOT e.now_met AND e.empty_without_completed
         )
         UPDATE content.facts f
         SET completed_at = CASE WHEN e.now_met THEN COALESCE(f.completed_at, now()) ELSE NULL END,
             completed_announced_at = CASE
                 WHEN e.now_met AND e.announce_eligible
                 THEN COALESCE(f.completed_announced_at, f.completed_at, now())
                 ELSE f.completed_announced_at
             END
         FROM evaluated e
         WHERE f.item_id = e.item_id AND f.student_id = e.student_id
           AND ((e.now_met AND (f.completed_at IS NULL
                                OR (e.announce_eligible AND f.completed_announced_at IS NULL)))
                OR (NOT e.now_met AND NOT e.empty_without_completed AND f.completed_at IS NOT NULL))",
        item,
        student,
        course
    )
    .execute(conn)
    .await?;
    Ok(())
}
