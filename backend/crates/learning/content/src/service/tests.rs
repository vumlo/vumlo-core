use crate::tests::db_test;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde_json::Map;

use std::sync::LazyLock;

use super::*;
use access::test_support::Role;
use auth::{self, Email, NewUser, PersonName};
use common::ApiError;
use teaching::CourseTitle;

static PROFILES: LazyLock<EffectiveProfiles> = LazyLock::new(EffectiveProfiles::unrestricted);

/// The `hundred` scale and the profiles of the code, as most tests want them.
fn rules() -> ItemRules<'static> {
    ItemRules {
        scale: GradingScale::Hundred,
        profiles: &PROFILES,
    }
}

/// Creates an item that names no file, so the verdict of the file check is the empty one. An item
/// that names files is created through `learning::items::create_item`, which checks them.
async fn create_item(
    conn: &mut PgConnection,
    actor: &Actor,
    rules: ItemRules<'_>,
    module_id: Uuid,
    title: ContentTitle,
    body: Option<Value>,
    assignment: Option<Assignment>,
) -> Result<Item, ContentError> {
    let input = match assignment {
        Some(assignment) => NewItemInput::assignment(title, body, assignment),
        None => NewItemInput::resource(
            title,
            crate::tests::item_type(activity::types::lecture::ID),
            body,
        ),
    };
    let creation = begin_create_item(conn, actor, rules, module_id, input).await?;
    finish_create_item(conn, actor, creation, &FileVerdict::default()).await
}

/// Two creators each read "the last position" before the other commits, so both pick the
/// same one. The unique constraint is deferred: neither insert waits for the other, and the
/// loser fails at its own commit. The steps run one after another on purpose, so the
/// interleaving is fixed by the code, not by timing.
#[tokio::test]
async fn two_creates_racing_for_the_last_position_one_gets_409() {
    db_test(async |pool| {
        let hash = auth::hash_password("irrelevant").await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        let user = auth::create_user_unaudited_for_tests(
            &mut tx,
            NewUser {
                email: Email::parse("owner@x.edu").unwrap(),
                name: PersonName::name("Owner").unwrap(),
                surname: PersonName::surname("Owner").unwrap(),
                kind: Role::Teacher.kind(),
                roles: auth::roles_for_tests(Role::Teacher),
            },
            hash,
        )
        .await
        .unwrap();
        let owner = Actor::for_tests(user.id, Role::Teacher, Uuid::now_v7());
        let course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Algebra").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let title = |text| ContentTitle::parse(text).unwrap();
        let mut winner = pool.begin().await.unwrap();
        let mut loser = pool.begin().await.unwrap();
        let first = create_module(&mut winner, &owner, course.id, title("First"), None)
            .await
            .unwrap();
        let second = create_module(&mut loser, &owner, course.id, title("Second"), None)
            .await
            .unwrap();
        assert_eq!((first.position, second.position), (1, 1));

        winner.commit().await.unwrap();
        let error = ContentError::from(loser.commit().await.expect_err("the position is taken"));
        assert!(matches!(error, ContentError::Conflict), "{error:?}");
        assert_eq!(
            ApiError::from(error).into_response().status(),
            StatusCode::CONFLICT
        );

        let mut conn = pool.acquire().await.unwrap();
        let ids = repo::module_ids(&mut conn, course.id, None).await.unwrap();
        assert_eq!(ids, [first.id], "only the winner is stored");

        // The client retries and now appends after the winner.
        let mut retry = pool.begin().await.unwrap();
        let again = create_module(&mut retry, &owner, course.id, title("Second"), None)
            .await
            .unwrap();
        retry.commit().await.unwrap();
        assert_eq!(again.position, 2);
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// The points lock (ADR-0022). Each test holds the lock in one transaction, starts a second
// writer, waits until that writer is observed blocked on the lock, and only then lets the
// first one commit. Nothing sleeps: the order is forced by the lock, not by timing.
// -----------------------------------------------------------------------------------------

use crate::tests::kind;
use activity::MaxPoints;
use activity::types::{form, quiz, text};

fn text(points: &str, is_bonus: bool) -> Assignment {
    Assignment {
        assignment_type: kind(text::ID),
        config: Map::new(),
        max_points: MaxPoints::parse(points).unwrap(),
        is_bonus,
        settings: Default::default(),
        class_on: None,
    }
}

fn points(text: &str) -> ItemPatch {
    ItemPatch {
        max_points: Some(MaxPoints::parse(text).unwrap()),
        ..ItemPatch::default()
    }
}

struct Course {
    pool: sqlx::PgPool,
    owner: Actor,
    module: Uuid,
}

async fn course(pool: sqlx::PgPool) -> Course {
    let hash = auth::hash_password("irrelevant").await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let user = auth::create_user_unaudited_for_tests(
        &mut tx,
        NewUser {
            email: Email::parse("owner@x.edu").unwrap(),
            name: PersonName::name("Owner").unwrap(),
            surname: PersonName::surname("Owner").unwrap(),
            kind: Role::Teacher.kind(),
            roles: auth::roles_for_tests(Role::Teacher),
        },
        hash,
    )
    .await
    .unwrap();
    let owner = Actor::for_tests(user.id, Role::Teacher, Uuid::now_v7());
    let course = teaching::create_course(
        &mut tx,
        &owner,
        CourseTitle::parse("Algebra").unwrap(),
        None,
        None,
    )
    .await
    .unwrap();
    let module = create_module(
        &mut tx,
        &owner,
        course.id,
        ContentTitle::parse("M").unwrap(),
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Course {
        pool,
        owner,
        module: module.id,
    }
}

impl Course {
    /// Creates an assignment in the given transaction on the `hundred` scale.
    async fn create(
        &self,
        conn: &mut PgConnection,
        points: &str,
        is_bonus: bool,
    ) -> Result<Item, ContentError> {
        create_item(
            conn,
            &self.owner,
            rules(),
            self.module,
            ContentTitle::parse("A").unwrap(),
            None,
            Some(text(points, is_bonus)),
        )
        .await
    }

    /// Creates and commits an assignment.
    async fn committed(&self, points: &str, is_bonus: bool) -> Uuid {
        let mut tx = self.pool.begin().await.unwrap();
        let item = self.create(&mut tx, points, is_bonus).await.unwrap();
        tx.commit().await.unwrap();
        item.id
    }

    async fn patch(
        &self,
        conn: &mut PgConnection,
        id: Uuid,
        patch: ItemPatch,
    ) -> Result<Item, ContentError> {
        // Nothing is submitted or graded in these tests: the facts of the modules above are empty.
        let update = begin_update_item(conn, &self.owner, rules(), id, patch).await?;
        finish_update_item(
            conn,
            &self.owner,
            update,
            AssignmentFacts::default(),
            &FileVerdict::default(),
        )
        .await
    }

    async fn assignment(&self, id: Uuid) -> Assignment {
        let mut conn = self.pool.acquire().await.unwrap();
        repo::find_assignment(&mut conn, id).await.unwrap().unwrap()
    }
}

/// ADR-0089: the regular assignments of a course may add up to more than 100 points on the
/// `hundred` scale; the gradebook cuts the total at the target, not the content at creation.
#[tokio::test]
async fn the_regular_assignments_of_a_course_may_add_up_to_more_than_a_hundred() {
    db_test(async |pool| {
        let course = course(pool).await;
        let x = course.committed("60", false).await;
        let y = course.committed("60", false).await;
        assert_ne!(x, y);

        // Raising one of them past what is left of 100 is allowed too.
        let mut tx = course.pool.begin().await.unwrap();
        course.patch(&mut tx, x, points("90")).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(course.assignment(x).await.max_points.to_string(), "90.00");
    })
    .await;
}

/// ADR-0097, ADR-0098: the stored type is read through the registry. A type no one installed (the
/// module that brought it was switched off or removed) reads as the unavailable stand-in that
/// keeps its id, so the rows around it stay readable; it is never a panic or a guess.
#[tokio::test]
async fn a_stored_type_is_read_through_the_registry_and_an_unknown_one_reads_as_unavailable() {
    db_test(async |pool| {
        let course = course(pool).await;
        let id = course.committed("10", false).await;
        assert_eq!(course.assignment(id).await.assignment_type, kind(text::ID));

        sqlx::query!(
            "UPDATE content.items SET type = 'gone_module' WHERE id = $1",
            id
        )
        .execute(&course.pool)
        .await
        .unwrap();
        let mut conn = course.pool.acquire().await.unwrap();
        let read = repo::find_assignment(&mut conn, id)
            .await
            .unwrap()
            .expect("the row is still there");
        assert_eq!(read.assignment_type.id(), "gone_module");
        assert!(read.assignment_type.kind().is_missing());
        assert_eq!(
            read.max_points.to_string(),
            "10.00",
            "its points are still known"
        );
    })
    .await;
}

async fn item_file_rows(pool: &sqlx::PgPool, item: Uuid) -> Vec<(Uuid, bool)> {
    let mut rows = sqlx::query!(
        "SELECT file_id, published FROM content.item_files WHERE item_id = $1",
        item
    )
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .map(|row| (row.file_id, row.published))
    .collect::<Vec<_>>();
    rows.sort();
    rows
}

#[tokio::test]
async fn item_files_are_replaced_per_copy_and_go_with_the_item_and_its_module() {
    db_test(async |pool| {
        let course = course(pool).await;
        let item = course.committed("10", false).await;
        let other = course.committed("10", false).await;
        let (a, b, c) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let mut conn = course.pool.acquire().await.unwrap();
        // A repeated id is stored once.
        repo::replace_item_files(&mut conn, item, false, &[a, b, b])
            .await
            .unwrap();
        repo::replace_item_files(&mut conn, item, true, &[a])
            .await
            .unwrap();
        repo::replace_item_files(&mut conn, other, false, &[c])
            .await
            .unwrap();
        let mut expected = vec![(a, false), (b, false), (a, true)];
        expected.sort();
        assert_eq!(item_file_rows(&course.pool, item).await, expected);

        // Rewriting one copy leaves the other and the other items alone.
        repo::replace_item_files(&mut conn, item, false, &[c])
            .await
            .unwrap();
        let mut expected = vec![(c, false), (a, true)];
        expected.sort();
        assert_eq!(item_file_rows(&course.pool, item).await, expected);
        repo::replace_item_files(&mut conn, item, false, &[])
            .await
            .unwrap();
        assert_eq!(item_file_rows(&course.pool, item).await, [(a, true)]);

        let deletion = begin_delete_item(&mut conn, &course.owner, item)
            .await
            .unwrap();
        finish_delete_item(&mut conn, &course.owner, deletion)
            .await
            .unwrap();
        assert!(item_file_rows(&course.pool, item).await.is_empty());
        assert_eq!(item_file_rows(&course.pool, other).await, [(c, false)]);

        let deletion = begin_delete_module(&mut conn, &course.owner, course.module)
            .await
            .unwrap();
        finish_delete_module(&mut conn, &course.owner, deletion)
            .await
            .unwrap();
        assert!(item_file_rows(&course.pool, other).await.is_empty());
    })
    .await;
}

fn lecture() -> Kind {
    crate::tests::item_type(activity::types::lecture::ID)
}

fn shared_file() -> Kind {
    crate::tests::item_type(activity::types::shared_file::ID)
}

fn text_type() -> Kind {
    crate::tests::item_type(text::ID)
}

fn body_of(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

#[test]
fn a_file_item_references_the_file_its_body_names() {
    let file = Uuid::now_v7();
    let body = body_of(json!({"file_id": file.to_string(), "description": {"v": 1, "blocks": []}}));
    assert_eq!(
        referenced_file_ids(shared_file(), &body, None).unwrap(),
        [file]
    );
}

#[test]
fn a_file_item_without_a_usable_file_id_references_nothing() {
    for body in [
        json!({}),
        json!({"description": {"v": 1, "blocks": []}}),
        json!({"file_id": "not-a-uuid"}),
        json!({"file_id": 7}),
        json!({"file_id": null}),
    ] {
        assert_eq!(
            referenced_file_ids(shared_file(), &body_of(body.clone()), None).unwrap(),
            Vec::<Uuid>::new(),
            "{body}"
        );
    }
}

#[test]
fn text_and_assignment_bodies_reference_the_files_their_blocks_name() {
    let (image, file) = (Uuid::now_v7(), Uuid::now_v7());
    let body = body_of(json!({"v": 1, "attachments": [], "blocks": [
        {"id": "a", "type": "image", "props": {"file_id": image.to_string()}},
        {"id": "b", "type": "file", "props": {"file_id": file.to_string()}},
        {"id": "c", "type": "image", "props": {"file_id": image.to_string()}},
    ]}));
    for item_type in [lecture(), text_type()] {
        assert_eq!(
            referenced_file_ids(item_type, &body, None).unwrap(),
            [image, file]
        );
    }
    // A body that is not a document is an error, never "no files".
    let stray = body_of(json!({"file_id": Uuid::now_v7().to_string()}));
    assert!(referenced_file_ids(lecture(), &stray, None).is_err());
}

#[test]
fn a_file_items_description_blocks_count_and_a_quiz_config_adds_its_images() {
    let (own, described, in_prompt) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let body = body_of(
        json!({"file_id": own.to_string(), "description": {"v": 1, "blocks": [
        {"id": "a", "type": "image", "props": {"file_id": described.to_string()}}]}}),
    );
    assert_eq!(
        referenced_file_ids(shared_file(), &body, None).unwrap(),
        [own, described]
    );

    let config = body_of(json!({"v": 1, "questions": [{
        "id": "q1", "type": "long_text", "points": "1",
        "prompt": {"v": 1, "blocks": [
            {"id": "a", "type": "image", "props": {"file_id": in_prompt.to_string()}}]}}]}));
    let text = body_of(json!({"v": 1, "blocks": []}));
    assert_eq!(
        referenced_file_ids(text_type(), &text, Some((kind(quiz::ID), &config))).unwrap(),
        [in_prompt]
    );
    // The other types hold no document in their config.
    assert!(
        referenced_file_ids(text_type(), &text, Some((kind(form::ID), &config)))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_config_or_document_the_parser_cannot_read_is_an_error_not_no_files() {
    let text = body_of(json!({"v": 1, "blocks": []}));
    // A quiz config of the wrong shape.
    let shapeless = body_of(json!({"questions": "none"}));
    assert!(referenced_file_ids(text_type(), &text, Some((kind(quiz::ID), &shapeless))).is_err());
    // A prompt that is not a document.
    let bad_prompt = body_of(json!({"v": 1, "questions": [{
        "id": "q1", "type": "long_text", "points": "1", "prompt": {"blocks": 3}}]}));
    assert!(referenced_file_ids(text_type(), &text, Some((kind(quiz::ID), &bad_prompt))).is_err());
    // A file item whose description is not a document.
    let body = body_of(json!({"description": {"v": 2}}));
    assert!(referenced_file_ids(shared_file(), &body, None).is_err());
}

#[tokio::test]
async fn set_due_at_changes_the_deadline_and_nothing_else_and_only_for_staff() {
    db_test(async |pool| {
        let course = course(pool).await;
        let id = course.committed("20", false).await;
        let due = "2030-05-01T10:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let before = course.assignment(id).await;

        let mut tx = course.pool.begin().await.unwrap();
        set_due_at(&mut tx, &course.owner, id, Some(due))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let after = course.assignment(id).await;
        assert_eq!(after.settings.due_at, Some(due));
        assert_eq!(after.settings.on_deadline, Some(OnDeadline::KeepDraft));
        assert_eq!(after.settings.accept_late, Some(false));
        assert_eq!(after.max_points, before.max_points);
        assert_eq!(after.is_bonus, before.is_bonus);

        let mut tx = course.pool.begin().await.unwrap();
        set_due_at(&mut tx, &course.owner, id, None).await.unwrap();
        tx.commit().await.unwrap();
        let cleared = course.assignment(id).await.settings;
        assert_eq!(
            (cleared.due_at, cleared.on_deadline, cleared.accept_late),
            (None, None, None)
        );

        // Someone who is not on the course cannot see the item, let alone change it.
        let stranger = Actor::for_tests(Uuid::now_v7(), Role::Student, Uuid::now_v7());
        let mut tx = course.pool.begin().await.unwrap();
        assert!(set_due_at(&mut tx, &stranger, id, Some(due)).await.is_err());
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// content.facts: what the access rules know about a student (ADR-0093)
// -----------------------------------------------------------------------------------------

type FactRow = (
    Option<DateTime<Utc>>,
    Option<Decimal>,
    Option<DateTime<Utc>>,
);

async fn student(pool: &sqlx::PgPool) -> Uuid {
    let hash = auth::hash_password("irrelevant").await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let user = auth::create_user_unaudited_for_tests(
        &mut tx,
        NewUser {
            email: Email::parse("student@x.edu").unwrap(),
            name: PersonName::name("Student").unwrap(),
            surname: PersonName::surname("Student").unwrap(),
            kind: Role::Student.kind(),
            roles: auth::roles_for_tests(Role::Student),
        },
        hash,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    user.id
}

async fn fact(pool: &sqlx::PgPool, item: Uuid, student: Uuid) -> Option<FactRow> {
    sqlx::query!(
        "SELECT submitted_at, published_score, marked_at FROM content.facts
         WHERE item_id = $1 AND student_id = $2",
        item,
        student
    )
    .fetch_optional(pool)
    .await
    .unwrap()
    .map(|row| (row.submitted_at, row.published_score, row.marked_at))
}

async fn mark(pool: &sqlx::PgPool, item: Uuid, student: Uuid) {
    sqlx::query!(
        "INSERT INTO content.facts (item_id, student_id, marked_at) VALUES ($1, $2, now())
         ON CONFLICT (item_id, student_id) DO UPDATE SET marked_at = now()",
        item,
        student
    )
    .execute(pool)
    .await
    .unwrap();
}

fn source(item: Uuid, student: Uuid, submitted: bool, score: Option<&str>) -> SourceFact {
    SourceFact {
        item_id: item,
        student_id: student,
        submitted_at: submitted.then(Utc::now),
        published_score: score.map(|text| text.parse().unwrap()),
    }
}

#[tokio::test]
async fn replacing_one_pair_sets_the_two_source_columns_and_keeps_the_mark() {
    db_test(async |pool| {
        let course = course(pool.clone()).await;
        let item = course.committed("10", false).await;
        let student = student(&pool).await;
        mark(&pool, item, student).await;
        let scope = FactScope::Pair {
            item_id: item,
            student_id: student,
        };
        let mut conn = pool.acquire().await.unwrap();

        replace_source_facts(
            &mut conn,
            &scope,
            &[source(item, student, true, Some("7.5"))],
        )
        .await
        .unwrap();
        let (submitted, score, marked) = fact(&pool, item, student).await.unwrap();
        assert!(submitted.is_some() && marked.is_some());
        assert_eq!(score, Some("7.5".parse().unwrap()));

        replace_source_facts(&mut conn, &scope, &[]).await.unwrap();
        let (submitted, score, marked) = fact(&pool, item, student).await.unwrap();
        assert_eq!((submitted, score), (None, None));
        assert!(marked.is_some(), "the mark is not a source fact");
    })
    .await;
}

#[tokio::test]
async fn a_row_left_with_nothing_is_deleted() {
    db_test(async |pool| {
        let course = course(pool.clone()).await;
        let item = course.committed("10", false).await;
        let student = student(&pool).await;
        let scope = FactScope::Pair {
            item_id: item,
            student_id: student,
        };
        let mut conn = pool.acquire().await.unwrap();
        replace_source_facts(&mut conn, &scope, &[source(item, student, true, None)])
            .await
            .unwrap();
        assert!(fact(&pool, item, student).await.is_some());

        replace_source_facts(&mut conn, &scope, &[]).await.unwrap();

        assert!(fact(&pool, item, student).await.is_none());
    })
    .await;
}

#[tokio::test]
async fn a_course_scope_replaces_its_own_rows_and_leaves_another_course() {
    db_test(async |pool| {
        let first = course(pool.clone()).await;
        let in_first = first.committed("10", false).await;
        // A second course of the same owner, with one assignment.
        let mut tx = pool.begin().await.unwrap();
        let other_course = teaching::create_course(
            &mut tx,
            &first.owner,
            CourseTitle::parse("Geometry").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let other_module = create_module(
            &mut tx,
            &first.owner,
            other_course.id,
            ContentTitle::parse("G").unwrap(),
            None,
        )
        .await
        .unwrap();
        let in_other = create_item(
            &mut tx,
            &first.owner,
            rules(),
            other_module.id,
            ContentTitle::parse("B").unwrap(),
            None,
            Some(text("10", false)),
        )
        .await
        .unwrap()
        .id;
        tx.commit().await.unwrap();
        let student = student(&pool).await;
        let mut conn = pool.acquire().await.unwrap();
        let both = [
            source(in_first, student, true, None),
            source(in_other, student, true, None),
        ];
        replace_source_facts(&mut conn, &FactScope::All, &both)
            .await
            .unwrap();

        let course_id = sqlx::query_scalar!(
            "SELECT course_id FROM content.items WHERE id = $1",
            in_first
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        replace_source_facts(&mut conn, &FactScope::Course(course_id), &[])
            .await
            .unwrap();

        assert!(fact(&pool, in_first, student).await.is_none());
        assert!(fact(&pool, in_other, student).await.is_some());
    })
    .await;
}

#[tokio::test]
async fn marking_twice_keeps_the_first_time_and_the_source_facts() {
    db_test(async |pool| {
        let course = course(pool.clone()).await;
        let item = course.committed("10", false).await;
        let student = student(&pool).await;
        let mut conn = pool.acquire().await.unwrap();
        let scope = FactScope::Pair {
            item_id: item,
            student_id: student,
        };
        replace_source_facts(&mut conn, &scope, &[source(item, student, true, Some("4"))])
            .await
            .unwrap();

        repo::mark_done(&mut conn, item, student).await.unwrap();
        let (_, _, first) = fact(&pool, item, student).await.unwrap();
        assert!(first.is_some(), "the mark is a fact");
        repo::mark_done(&mut conn, item, student).await.unwrap();

        let (submitted, score, marked) = fact(&pool, item, student).await.unwrap();
        assert_eq!(marked, first, "the first mark stays");
        assert!(submitted.is_some() && score.is_some(), "the sources stay");
    })
    .await;
}

#[tokio::test]
async fn unmarking_keeps_a_submitted_fact_and_deletes_an_empty_row() {
    db_test(async |pool| {
        let course = course(pool.clone()).await;
        let (submitted_item, marked_item) = (
            course.committed("10", false).await,
            course.committed("10", false).await,
        );
        let student = student(&pool).await;
        let mut conn = pool.acquire().await.unwrap();
        replace_source_facts(
            &mut conn,
            &FactScope::All,
            &[source(submitted_item, student, true, None)],
        )
        .await
        .unwrap();
        repo::mark_done(&mut conn, submitted_item, student)
            .await
            .unwrap();
        repo::mark_done(&mut conn, marked_item, student)
            .await
            .unwrap();
        assert!(fact(&pool, marked_item, student).await.unwrap().2.is_some());

        repo::unmark_done(&mut conn, submitted_item, student)
            .await
            .unwrap();
        repo::unmark_done(&mut conn, marked_item, student)
            .await
            .unwrap();

        let (submitted, _, marked) = fact(&pool, submitted_item, student).await.unwrap();
        assert!(submitted.is_some() && marked.is_none());
        assert!(fact(&pool, marked_item, student).await.is_none());
        // With no mark it does nothing.
        repo::unmark_done(&mut conn, marked_item, student)
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn deleting_the_item_deletes_its_facts() {
    db_test(async |pool| {
        let course = course(pool.clone()).await;
        let item = course.committed("10", false).await;
        let student = student(&pool).await;
        mark(&pool, item, student).await;

        sqlx::query!("DELETE FROM content.items WHERE id = $1", item)
            .execute(&pool)
            .await
            .unwrap();

        assert!(fact(&pool, item, student).await.is_none());
    })
    .await;
}

// -----------------------------------------------------------------------------------------
// Per-item completion policies, rule guards, marked assignments, and row retention (ADR-0099)
// -----------------------------------------------------------------------------------------

use crate::model::{CompletionPolicyInput, CompletionPolicyKind, ConditionInput, ConditionKind};
use crate::routes::under_assignment;
use access::CourseRole;
use activity::types::no_submission;

fn policy_input(kind: CompletionPolicyKind, points: Option<&str>) -> CompletionPolicyInput {
    CompletionPolicyInput {
        kind,
        points: points.map(str::to_owned),
    }
}

fn no_sub(points: &str) -> Assignment {
    Assignment {
        assignment_type: kind(no_submission::ID),
        config: Map::new(),
        max_points: MaxPoints::parse(points).unwrap(),
        is_bonus: false,
        settings: Default::default(),
        class_on: None,
    }
}

fn assert_422_field(error: ContentError, expected_field: &str) {
    let api = ApiError::from(error);
    match &api {
        ApiError::Unprocessable { errors, .. } => {
            assert_eq!(errors[0].field, expected_field, "{errors:?}");
        }
        other => panic!("expected 422 Unprocessable on {expected_field}, got {other:?}"),
    }
    assert_eq!(
        api.into_response().status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

async fn create_with_policy(
    conn: &mut PgConnection,
    owner: &Actor,
    module_id: Uuid,
    input: NewItemInput,
) -> Result<Item, ContentError> {
    let creation = begin_create_item(conn, owner, rules(), module_id, input).await?;
    finish_create_item(conn, owner, creation, &FileVerdict::default()).await
}

#[tokio::test]
async fn create_and_update_item_validates_policy_capabilities_and_score_at_least() {
    db_test(async |pool| {
        let course = course(pool).await;
        let title = |s| ContentTitle::parse(s).unwrap();
        let mut tx = course.pool.begin().await.unwrap();

        // Defaults by activity type.
        let default_lecture = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::resource(title("Lec"), lecture(), None),
        )
        .await
        .unwrap();
        assert_eq!(default_lecture.completion_policy, CompletionPolicy::Marked);

        let default_no_sub = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::assignment(title("InClass"), None, no_sub("10")),
        )
        .await
        .unwrap();
        assert_eq!(default_no_sub.completion_policy, CompletionPolicy::Graded);

        let default_text = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::assignment(title("Essay"), None, text("10", false)),
        )
        .await
        .unwrap();
        assert_eq!(
            default_text.completion_policy,
            CompletionPolicy::SubmittedOrGraded
        );

        // Rejects `submitted` / `graded` / `score_at_least` on `lecture` with 422 on `completion_policy`.
        for kind in [
            CompletionPolicyKind::Submitted,
            CompletionPolicyKind::Graded,
            CompletionPolicyKind::ScoreAtLeast,
        ] {
            let input = NewItemInput::resource(title("BadLec"), lecture(), None)
                .with_completion_policy(Some(policy_input(
                    kind,
                    (kind == CompletionPolicyKind::ScoreAtLeast).then_some("5"),
                )));
            let err = begin_create_item(&mut tx, &course.owner, rules(), course.module, input)
                .await
                .unwrap_err();
            assert_422_field(err, "completion_policy");
        }

        // Rejects points on non-score_at_least policy with 422 on `completion_policy.points`.
        let err = begin_create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            NewItemInput::resource(title("PointsOnMarked"), lecture(), None)
                .with_completion_policy(Some(policy_input(
                    CompletionPolicyKind::Marked,
                    Some("1"),
                ))),
        )
        .await
        .unwrap_err();
        assert_422_field(err, "completion_policy.points");

        // Rejects `submitted` on `no_submission` with 422 on `completion_policy`.
        let err = begin_create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            NewItemInput::assignment(title("BadNoSub"), None, no_sub("10"))
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::Submitted, None))),
        )
        .await
        .unwrap_err();
        assert_422_field(err, "completion_policy");

        // Rejects `score_at_least` > `max_points` with 422 on `completion_policy.points` (and `under_assignment` keeps top-level field).
        let err = begin_create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            NewItemInput::assignment(title("TooHigh"), None, text("10", false))
                .with_completion_policy(Some(policy_input(
                    CompletionPolicyKind::ScoreAtLeast,
                    Some("11"),
                ))),
        )
        .await
        .unwrap_err();
        match under_assignment(err) {
            ApiError::Unprocessable { errors, .. } => {
                assert_eq!(errors[0].field, "completion_policy.points");
            }
            other => panic!("expected 422 on completion_policy.points, got {other:?}"),
        }

        // Rejects 0, negative/malformed, > 2 decimals, and missing points on `score_at_least`.
        for bad in [None, Some("0"), Some("1.234"), Some("-1"), Some("abc")] {
            let err = begin_create_item(
                &mut tx,
                &course.owner,
                rules(),
                course.module,
                NewItemInput::assignment(title("BadPts"), None, text("10", false))
                    .with_completion_policy(Some(policy_input(
                        CompletionPolicyKind::ScoreAtLeast,
                        bad,
                    ))),
            )
            .await
            .unwrap_err();
            assert_422_field(err, "completion_policy.points");
        }

        // Accepts valid `score_at_least` <= `max_points`.
        let threshold_item = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::assignment(title("Scored"), None, text("10", false))
                .with_completion_policy(Some(policy_input(
                    CompletionPolicyKind::ScoreAtLeast,
                    Some("7.5"),
                ))),
        )
        .await
        .unwrap();
        assert_eq!(
            threshold_item.completion_policy,
            CompletionPolicy::ScoreAtLeast(Decimal::new(750, 2))
        );

        // Update rejects invalid policy on lecture.
        let err = course
            .patch(
                &mut tx,
                default_lecture.id,
                ItemPatch {
                    completion_policy: Some(policy_input(CompletionPolicyKind::Submitted, None)),
                    ..ItemPatch::default()
                },
            )
            .await
            .unwrap_err();
        assert_422_field(err, "completion_policy");

        // Update rejects `score_at_least` > current `max_points`.
        let err = course
            .patch(
                &mut tx,
                threshold_item.id,
                ItemPatch {
                    completion_policy: Some(policy_input(
                        CompletionPolicyKind::ScoreAtLeast,
                        Some("10.01"),
                    )),
                    ..ItemPatch::default()
                },
            )
            .await
            .unwrap_err();
        assert_422_field(err, "completion_policy.points");

        // Rejects lowering `max_points` below stored `completion_min_score` with 422 on `max_points`.
        let err = course
            .patch(&mut tx, threshold_item.id, points("5"))
            .await
            .unwrap_err();
        assert_422_field(err, "max_points");

        // Lowering `max_points` while also updating `completion_policy` to fit succeeds.
        let updated = course
            .patch(
                &mut tx,
                threshold_item.id,
                ItemPatch {
                    max_points: Some(MaxPoints::parse("5").unwrap()),
                    completion_policy: Some(policy_input(
                        CompletionPolicyKind::ScoreAtLeast,
                        Some("4.5"),
                    )),
                    ..ItemPatch::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            updated.completion_policy,
            CompletionPolicy::ScoreAtLeast(Decimal::new(450, 2))
        );
        assert_eq!(updated.assignment.unwrap().max_points.to_string(), "5.00");

        tx.commit().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn setting_policy_none_when_access_rule_waits_returns_409_and_rule_targeting_none_returns_422()
 {
    db_test(async |pool| {
        let course = course(pool).await;
        let title = |s| ContentTitle::parse(s).unwrap();
        let mut tx = course.pool.begin().await.unwrap();

        let a = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("A"),
            None,
            None,
        )
        .await
        .unwrap();
        let b = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("B"),
            None,
            None,
        )
        .await
        .unwrap();
        let none_item = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::resource(title("Optional"), lecture(), None)
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::None, None))),
        )
        .await
        .unwrap();

        // Adding Completed(Item(none_item)) returns 422 on `access_rule.all[0].item_id`.
        let err = course
            .patch(
                &mut tx,
                b.id,
                ItemPatch {
                    access_rule: Some(vec![ConditionInput {
                        kind: ConditionKind::Completed,
                        item_id: Some(none_item.id),
                        module_id: None,
                        points: None,
                    }]),
                    ..ItemPatch::default()
                },
            )
            .await
            .unwrap_err();
        assert_422_field(err, "access_rule.all[0].item_id");

        // Adding Completed(Item(a)) succeeds; then setting `a`'s policy to `none` returns 409 Conflict.
        course
            .patch(
                &mut tx,
                b.id,
                ItemPatch {
                    access_rule: Some(vec![ConditionInput {
                        kind: ConditionKind::Completed,
                        item_id: Some(a.id),
                        module_id: None,
                        points: None,
                    }]),
                    ..ItemPatch::default()
                },
            )
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let mut tx = course.pool.begin().await.unwrap();
        let err = course
            .patch(
                &mut tx,
                a.id,
                ItemPatch {
                    completion_policy: Some(policy_input(CompletionPolicyKind::None, None)),
                    ..ItemPatch::default()
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, ContentError::RuleDependsOnCompletion),
            "{err:?}"
        );
        assert_eq!(
            ApiError::from(err).into_response().status(),
            StatusCode::CONFLICT
        );
        tx.rollback().await.unwrap();

        // Removing the rule lets `a` become `none`.
        let mut tx = course.pool.begin().await.unwrap();
        course
            .patch(
                &mut tx,
                b.id,
                ItemPatch {
                    access_rule: Some(vec![]),
                    ..ItemPatch::default()
                },
            )
            .await
            .unwrap();
        let updated = course
            .patch(
                &mut tx,
                a.id,
                ItemPatch {
                    completion_policy: Some(policy_input(CompletionPolicyKind::None, None)),
                    ..ItemPatch::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.completion_policy, CompletionPolicy::None);
        tx.commit().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn mark_done_allowed_on_assignment_with_marked_policy_and_refused_on_lecture_with_none_policy()
 {
    db_test(async |pool| {
        let course = course(pool).await;
        let title = |s| ContentTitle::parse(s).unwrap();
        let student_id = student(&course.pool).await;
        let student_actor = Actor::for_tests(student_id, Role::Student, Uuid::now_v7());

        let mut tx = course.pool.begin().await.unwrap();
        let course_id = sqlx::query_scalar!(
            r#"SELECT course_id FROM content.modules WHERE id = $1"#,
            course.module
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        teaching::put_member(
            &mut tx,
            &course.owner,
            course_id,
            student_id,
            CourseRole::Student,
        )
        .await
        .unwrap();
        teaching::publish_course(&mut tx, &course.owner, course_id)
            .await
            .unwrap();

        let marked_assign = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::assignment(title("SelfCheckTask"), None, text("10", false))
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::Marked, None))),
        )
        .await
        .unwrap();

        let none_lec = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::resource(title("OptionalRead"), lecture(), None)
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::None, None))),
        )
        .await
        .unwrap();

        let submitted_assign = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("Homework"),
            None,
            Some(text("10", false)),
        )
        .await
        .unwrap();

        publish_module(&mut tx, &course.owner, course.module, true)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let mut tx = course.pool.begin().await.unwrap();
        mark_done(&mut tx, &student_actor, marked_assign.id)
            .await
            .unwrap();
        let facts = repo::facts(&mut tx, course_id, student_id).await.unwrap();
        assert!(facts.done_items.contains(&marked_assign.id));

        unmark_done(&mut tx, &student_actor, marked_assign.id)
            .await
            .unwrap();
        let facts = repo::facts(&mut tx, course_id, student_id).await.unwrap();
        assert!(!facts.done_items.contains(&marked_assign.id));

        let err = mark_done(&mut tx, &student_actor, none_lec.id)
            .await
            .unwrap_err();
        assert!(matches!(err, ContentError::CompletesItself), "{err:?}");
        assert_eq!(
            ApiError::from(err).into_response().status(),
            StatusCode::CONFLICT
        );

        let err = mark_done(&mut tx, &student_actor, submitted_assign.id)
            .await
            .unwrap_err();
        assert!(matches!(err, ContentError::CompletesItself), "{err:?}");
        tx.commit().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn unmark_done_enforces_marked_policy_and_allows_marked_assignments() {
    db_test(async |pool| {
        let course = course(pool).await;
        let title = |s| ContentTitle::parse(s).unwrap();
        let student_id = student(&course.pool).await;
        let student_actor = Actor::for_tests(student_id, Role::Student, Uuid::now_v7());

        let mut tx = course.pool.begin().await.unwrap();
        let course_id = sqlx::query_scalar!(
            r#"SELECT course_id FROM content.modules WHERE id = $1"#,
            course.module
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        teaching::put_member(
            &mut tx,
            &course.owner,
            course_id,
            student_id,
            CourseRole::Student,
        )
        .await
        .unwrap();
        teaching::publish_course(&mut tx, &course.owner, course_id)
            .await
            .unwrap();

        let marked_assign = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::assignment(title("MarkedAssign"), None, no_sub("10"))
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::Marked, None))),
        )
        .await
        .unwrap();
        let none_lec = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::resource(title("NoneLec"), lecture(), None)
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::None, None))),
        )
        .await
        .unwrap();
        let submitted_assign = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("SubmittedAssign"),
            None,
            Some(text("10", false)),
        )
        .await
        .unwrap();
        let graded_assign = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::assignment(title("GradedAssign"), None, no_sub("10"))
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::Graded, None))),
        )
        .await
        .unwrap();
        let score_assign = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::assignment(title("ScoreAssign"), None, no_sub("10"))
                .with_completion_policy(Some(policy_input(
                    CompletionPolicyKind::ScoreAtLeast,
                    Some("5"),
                ))),
        )
        .await
        .unwrap();

        publish_module(&mut tx, &course.owner, course.module, true)
            .await
            .unwrap();

        replace_source_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: submitted_assign.id,
                student_id,
            },
            &[source(submitted_assign.id, student_id, true, None)],
        )
        .await
        .unwrap();
        evaluate_item_completion(&mut tx, submitted_assign.id, student_id)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let mut tx = course.pool.begin().await.unwrap();
        mark_done(&mut tx, &student_actor, marked_assign.id)
            .await
            .unwrap();
        unmark_done(&mut tx, &student_actor, marked_assign.id)
            .await
            .unwrap();
        // Idempotent when the item has `marked` policy and no mark.
        unmark_done(&mut tx, &student_actor, marked_assign.id)
            .await
            .unwrap();
        let facts = repo::facts(&mut tx, course_id, student_id).await.unwrap();
        assert!(!facts.done_items.contains(&marked_assign.id));

        for item_id in [
            none_lec.id,
            submitted_assign.id,
            graded_assign.id,
            score_assign.id,
        ] {
            let err = unmark_done(&mut tx, &student_actor, item_id)
                .await
                .unwrap_err();
            assert!(matches!(err, ContentError::CompletesItself), "{err:?}");
            assert_eq!(
                ApiError::from(err).into_response().status(),
                StatusCode::CONFLICT
            );
        }
        tx.commit().await.unwrap();

        let (submitted, _, _) = fact(&course.pool, submitted_assign.id, student_id)
            .await
            .unwrap();
        assert!(submitted.is_some());
    })
    .await;
}

#[tokio::test]
async fn copy_course_content_copies_completion_policy_and_min_score() {
    db_test(async |pool| {
        let course = course(pool).await;
        let title = |s| ContentTitle::parse(s).unwrap();
        let mut tx = course.pool.begin().await.unwrap();
        let from_course_id = sqlx::query_scalar!(
            r#"SELECT course_id FROM content.modules WHERE id = $1"#,
            course.module
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();

        let none_lec = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::resource(title("Optional"), lecture(), None)
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::None, None))),
        )
        .await
        .unwrap();
        let marked_assign = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::assignment(title("Practice"), None, text("10", false))
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::Marked, None))),
        )
        .await
        .unwrap();
        let scored_assign = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::assignment(title("Threshold"), None, text("20", false))
                .with_completion_policy(Some(policy_input(
                    CompletionPolicyKind::ScoreAtLeast,
                    Some("12.5"),
                ))),
        )
        .await
        .unwrap();

        let target = teaching::create_course(
            &mut tx,
            &course.owner,
            CourseTitle::parse("Target").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let copied = copy_course_content(&mut tx, from_course_id, target.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let find_copy = |old: Uuid| {
            copied
                .items
                .iter()
                .find(|&&(o, _)| o == old)
                .map(|&(_, new)| new)
                .unwrap()
        };
        let mut conn = course.pool.acquire().await.unwrap();
        assert_eq!(
            get_item(&mut conn, &course.owner, find_copy(none_lec.id))
                .await
                .unwrap()
                .item
                .completion_policy,
            CompletionPolicy::None
        );
        assert_eq!(
            get_item(&mut conn, &course.owner, find_copy(marked_assign.id))
                .await
                .unwrap()
                .item
                .completion_policy,
            CompletionPolicy::Marked
        );
        assert_eq!(
            get_item(&mut conn, &course.owner, find_copy(scored_assign.id))
                .await
                .unwrap()
                .item
                .completion_policy,
            CompletionPolicy::ScoreAtLeast(Decimal::new(1250, 2))
        );
    })
    .await;
}

#[tokio::test]
async fn unmark_done_and_clear_source_facts_retain_rows_when_completed_announced_at_is_set() {
    db_test(async |pool| {
        let course = course(pool).await;
        let title = |s| ContentTitle::parse(s).unwrap();
        let student_id = student(&course.pool).await;
        let mut tx = course.pool.begin().await.unwrap();

        let lec_marked_announced = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("Announced"),
            None,
            None,
        )
        .await
        .unwrap();
        let lec_marked_unannounced = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("Unannounced"),
            None,
            None,
        )
        .await
        .unwrap();
        let assign_announced = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("SubmittedAnnounced"),
            None,
            Some(text("10", false)),
        )
        .await
        .unwrap();

        sqlx::query!(
            "INSERT INTO content.facts (item_id, student_id, marked_at, completed_at, completed_announced_at)
             VALUES ($1, $2, now(), now(), now())",
            lec_marked_announced.id,
            student_id
        )
        .execute(&mut *tx)
        .await
        .unwrap();

        sqlx::query!(
            "INSERT INTO content.facts (item_id, student_id, marked_at, completed_at)
             VALUES ($1, $2, now(), now())",
            lec_marked_unannounced.id,
            student_id
        )
        .execute(&mut *tx)
        .await
        .unwrap();

        sqlx::query!(
            "INSERT INTO content.facts (item_id, student_id, submitted_at, published_score, completed_at, completed_announced_at)
             VALUES ($1, $2, now(), 8.00, now(), now())",
            assign_announced.id,
            student_id
        )
        .execute(&mut *tx)
        .await
        .unwrap();

        repo::unmark_done(&mut tx, lec_marked_announced.id, student_id)
            .await
            .unwrap();
        repo::unmark_done(&mut tx, lec_marked_unannounced.id, student_id)
            .await
            .unwrap();
        repo::clear_source_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: assign_announced.id,
                student_id,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        // Row with completed_announced_at is retained with marked_at and completed_at cleared.
        let retained_marked = sqlx::query!(
            "SELECT marked_at, completed_at, completed_announced_at FROM content.facts
             WHERE item_id = $1 AND student_id = $2",
            lec_marked_announced.id,
            student_id
        )
        .fetch_one(&course.pool)
        .await
        .unwrap();
        assert!(retained_marked.marked_at.is_none());
        assert!(retained_marked.completed_at.is_none());
        assert!(retained_marked.completed_announced_at.is_some());

        // Row without completed_announced_at is deleted.
        assert!(fact(&course.pool, lec_marked_unannounced.id, student_id).await.is_none());

        // Source facts cleared, row with completed_announced_at retained.
        let retained_assign = sqlx::query!(
            "SELECT submitted_at, published_score, completed_announced_at FROM content.facts
             WHERE item_id = $1 AND student_id = $2",
            assign_announced.id,
            student_id
        )
        .fetch_one(&course.pool)
        .await
        .unwrap();
        assert!(retained_assign.submitted_at.is_none());
        assert!(retained_assign.published_score.is_none());
        assert!(retained_assign.completed_announced_at.is_some());
    })
    .await;
}

#[tokio::test]
async fn facts_evaluates_stored_completion_policy_for_done_items() {
    db_test(async |pool| {
        let course = course(pool).await;
        let title = |s| ContentTitle::parse(s).unwrap();
        let student_id = student(&course.pool).await;
        let mut tx = course.pool.begin().await.unwrap();
        let course_id = sqlx::query_scalar!(
            r#"SELECT course_id FROM content.modules WHERE id = $1"#,
            course.module
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();

        let scored = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::assignment(title("Min8"), None, text("10", false))
                .with_completion_policy(Some(policy_input(
                    CompletionPolicyKind::ScoreAtLeast,
                    Some("8"),
                ))),
        )
        .await
        .unwrap();

        let none_lec = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::resource(title("NoneLec"), lecture(), None)
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::None, None))),
        )
        .await
        .unwrap();

        replace_source_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: scored.id,
                student_id,
            },
            &[source(scored.id, student_id, true, Some("7.99"))],
        )
        .await
        .unwrap();
        repo::mark_done(&mut tx, none_lec.id, student_id)
            .await
            .unwrap();
        let facts = repo::facts(&mut tx, course_id, student_id).await.unwrap();
        assert!(!facts.done_items.contains(&scored.id));
        assert!(!facts.done_items.contains(&none_lec.id));

        replace_source_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: scored.id,
                student_id,
            },
            &[source(scored.id, student_id, true, Some("8.00"))],
        )
        .await
        .unwrap();
        let facts = repo::facts(&mut tx, course_id, student_id).await.unwrap();
        assert!(facts.done_items.contains(&scored.id));
        tx.commit().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn evaluate_item_completion_requires_active_student_and_handles_missing_or_empty_unmet_rows()
{
    db_test(async |pool| {
        let course = course(pool).await;
        let title = |s| ContentTitle::parse(s).unwrap();
        let active_student = student(&course.pool).await;
        let outsider_id = auth::create_user_unaudited_for_tests(
            &mut course.pool.acquire().await.unwrap(),
            NewUser {
                email: Email::parse("outsider-eval@x.edu").unwrap(),
                name: PersonName::name("Out").unwrap(),
                surname: PersonName::surname("Sider").unwrap(),
                kind: Role::Student.kind(),
                roles: auth::roles_for_tests(Role::Student),
            },
            auth::hash_password("irrelevant").await.unwrap(),
        )
        .await
        .unwrap()
        .id;

        let mut tx = course.pool.begin().await.unwrap();
        let course_id = sqlx::query_scalar!(
            r#"SELECT course_id FROM content.modules WHERE id = $1"#,
            course.module
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        teaching::put_member(
            &mut tx,
            &course.owner,
            course_id,
            active_student,
            CourseRole::Student,
        )
        .await
        .unwrap();
        teaching::publish_course(&mut tx, &course.owner, course_id)
            .await
            .unwrap();

        let lec = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("VisibleLec"),
            None,
            None,
        )
        .await
        .unwrap();
        publish_module(&mut tx, &course.owner, course.module, true)
            .await
            .unwrap();

        // Missing item returns false/false without error.
        let missing = evaluate_item_completion(&mut tx, Uuid::now_v7(), active_student)
            .await
            .unwrap();
        assert_eq!(
            missing,
            ItemCompletionOutcome {
                completed: false,
                newly_announced: false,
            }
        );

        // Non-enrolled user does not announce even when item is visible and marked.
        repo::mark_done(&mut tx, lec.id, outsider_id).await.unwrap();
        let non_member = evaluate_item_completion(&mut tx, lec.id, outsider_id)
            .await
            .unwrap();
        assert_eq!(
            non_member,
            ItemCompletionOutcome {
                completed: true,
                newly_announced: false,
            }
        );
        let outsider_fact = sqlx::query!(
            "SELECT completed_at, completed_announced_at FROM content.facts
             WHERE item_id = $1 AND student_id = $2",
            lec.id,
            outsider_id
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert!(outsider_fact.completed_at.is_some());
        assert!(outsider_fact.completed_announced_at.is_none());

        // Active student announces once, then subsequent evaluation does not re-announce.
        repo::mark_done(&mut tx, lec.id, active_student)
            .await
            .unwrap();
        let first = evaluate_item_completion(&mut tx, lec.id, active_student)
            .await
            .unwrap();
        assert_eq!(
            first,
            ItemCompletionOutcome {
                completed: true,
                newly_announced: true,
            }
        );
        let second = evaluate_item_completion(&mut tx, lec.id, active_student)
            .await
            .unwrap();
        assert_eq!(
            second,
            ItemCompletionOutcome {
                completed: true,
                newly_announced: false,
            }
        );

        // A stale row holding only completed_at whose policy is now unmet (none) is deleted.
        let none_lec = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::resource(title("NoneItem"), lecture(), None)
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::None, None))),
        )
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO content.facts (item_id, student_id, completed_at) VALUES ($1, $2, now())",
            none_lec.id,
            active_student
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        let none_outcome = evaluate_item_completion(&mut tx, none_lec.id, active_student)
            .await
            .unwrap();
        assert_eq!(
            none_outcome,
            ItemCompletionOutcome {
                completed: false,
                newly_announced: false,
            }
        );
        tx.commit().await.unwrap();

        assert!(
            fact(&course.pool, none_lec.id, active_student)
                .await
                .is_none()
        );
        let events = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM events.outbox WHERE type = 'activity.completed'"#
        )
        .fetch_one(&course.pool)
        .await
        .unwrap();
        assert_eq!(events, 1);
    })
    .await;
}

#[tokio::test]
async fn evaluate_item_completion_preserves_completed_at_when_hidden_item_becomes_visible() {
    db_test(async |pool| {
        let course = course(pool).await;
        let title = |s| ContentTitle::parse(s).unwrap();
        let active_student = student(&course.pool).await;

        let mut tx = course.pool.begin().await.unwrap();
        let course_id = sqlx::query_scalar!(
            r#"SELECT course_id FROM content.modules WHERE id = $1"#,
            course.module
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        teaching::put_member(
            &mut tx,
            &course.owner,
            course_id,
            active_student,
            CourseRole::Student,
        )
        .await
        .unwrap();
        teaching::publish_course(&mut tx, &course.owner, course_id)
            .await
            .unwrap();

        let future_item = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::assignment(title("FutureGraded"), None, no_sub("10"))
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::Graded, None))),
        )
        .await
        .unwrap();
        publish_module(&mut tx, &course.owner, course.module, true)
            .await
            .unwrap();
        let future = Utc::now() + chrono::Duration::days(1);
        course
            .patch(
                &mut tx,
                future_item.id,
                ItemPatch {
                    publish_at: Some(Some(future)),
                    ..ItemPatch::default()
                },
            )
            .await
            .unwrap();

        // Created after publish_module, so it starts as a draft.
        let draft_item = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("DraftSubmitted"),
            None,
            Some(text("10", false)),
        )
        .await
        .unwrap();

        replace_source_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: draft_item.id,
                student_id: active_student,
            },
            &[source(draft_item.id, active_student, true, None)],
        )
        .await
        .unwrap();
        replace_source_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: future_item.id,
                student_id: active_student,
            },
            &[source(future_item.id, active_student, false, Some("9"))],
        )
        .await
        .unwrap();

        for item_id in [draft_item.id, future_item.id] {
            let outcome = evaluate_item_completion(&mut tx, item_id, active_student)
                .await
                .unwrap();
            assert_eq!(
                outcome,
                ItemCompletionOutcome {
                    completed: true,
                    newly_announced: false,
                }
            );
        }
        tx.commit().await.unwrap();

        let original_draft_at = chrono::DateTime::from_timestamp(
            (Utc::now() - chrono::Duration::hours(2)).timestamp(),
            0,
        )
        .unwrap();
        let original_future_at = chrono::DateTime::from_timestamp(
            (Utc::now() - chrono::Duration::hours(3)).timestamp(),
            0,
        )
        .unwrap();
        for (item_id, completed_at) in [
            (draft_item.id, original_draft_at),
            (future_item.id, original_future_at),
        ] {
            sqlx::query!(
                "UPDATE content.facts SET completed_at = $3
                 WHERE item_id = $1 AND student_id = $2",
                item_id,
                active_student,
                completed_at
            )
            .execute(&course.pool)
            .await
            .unwrap();
        }
        let events_before = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM events.outbox WHERE type = 'activity.completed'"#
        )
        .fetch_one(&course.pool)
        .await
        .unwrap();
        assert_eq!(events_before, 0);

        let mut tx = course.pool.begin().await.unwrap();
        publish_item(&mut tx, &course.owner, draft_item.id)
            .await
            .unwrap();
        course
            .patch(
                &mut tx,
                future_item.id,
                ItemPatch {
                    publish_at: Some(None),
                    ..ItemPatch::default()
                },
            )
            .await
            .unwrap();

        for item_id in [draft_item.id, future_item.id] {
            let first = evaluate_item_completion(&mut tx, item_id, active_student)
                .await
                .unwrap();
            assert_eq!(
                first,
                ItemCompletionOutcome {
                    completed: true,
                    newly_announced: true,
                }
            );
            let second = evaluate_item_completion(&mut tx, item_id, active_student)
                .await
                .unwrap();
            assert_eq!(
                second,
                ItemCompletionOutcome {
                    completed: true,
                    newly_announced: false,
                }
            );
        }
        tx.commit().await.unwrap();

        for (item_id, expected_completed_at) in [
            (draft_item.id, original_draft_at),
            (future_item.id, original_future_at),
        ] {
            let row = sqlx::query!(
                "SELECT completed_at, completed_announced_at FROM content.facts
                 WHERE item_id = $1 AND student_id = $2",
                item_id,
                active_student
            )
            .fetch_one(&course.pool)
            .await
            .unwrap();
            assert_eq!(row.completed_at, Some(expected_completed_at));
            assert!(row.completed_announced_at.is_some());
            assert!(row.completed_announced_at > Some(expected_completed_at));
        }

        let events_after = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM events.outbox WHERE type = 'activity.completed'"#
        )
        .fetch_one(&course.pool)
        .await
        .unwrap();
        assert_eq!(events_after, 2);
    })
    .await;
}

#[tokio::test]
async fn rebuild_item_completions_recomputes_and_cleans_unmet_rows_without_events() {
    db_test(async |pool| {
        let course = course(pool).await;
        let title = |s| ContentTitle::parse(s).unwrap();
        let student_id = student(&course.pool).await;
        let outsider_id = auth::create_user_unaudited_for_tests(
            &mut course.pool.acquire().await.unwrap(),
            NewUser {
                email: Email::parse("outsider-rebuild@x.edu").unwrap(),
                name: PersonName::name("Out").unwrap(),
                surname: PersonName::surname("Rebuild").unwrap(),
                kind: Role::Student.kind(),
                roles: auth::roles_for_tests(Role::Student),
            },
            auth::hash_password("irrelevant").await.unwrap(),
        )
        .await
        .unwrap()
        .id;

        let mut tx = course.pool.begin().await.unwrap();
        let course_id = sqlx::query_scalar!(
            r#"SELECT course_id FROM content.modules WHERE id = $1"#,
            course.module
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        teaching::put_member(
            &mut tx,
            &course.owner,
            course_id,
            student_id,
            CourseRole::Student,
        )
        .await
        .unwrap();
        teaching::publish_course(&mut tx, &course.owner, course_id)
            .await
            .unwrap();

        let visible_marked = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("VisibleMarked"),
            None,
            None,
        )
        .await
        .unwrap();
        let future_marked = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("FutureMarked"),
            None,
            None,
        )
        .await
        .unwrap();
        let none_empty = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::resource(title("NoneEmpty"), lecture(), None)
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::None, None))),
        )
        .await
        .unwrap();
        let none_announced = create_with_policy(
            &mut tx,
            &course.owner,
            course.module,
            NewItemInput::resource(title("NoneAnnounced"), lecture(), None)
                .with_completion_policy(Some(policy_input(CompletionPolicyKind::None, None))),
        )
        .await
        .unwrap();
        publish_module(&mut tx, &course.owner, course.module, true)
            .await
            .unwrap();

        let future = Utc::now() + chrono::Duration::days(1);
        let update = begin_update_item(
            &mut tx,
            &course.owner,
            rules(),
            future_marked.id,
            ItemPatch {
                publish_at: Some(Some(future)),
                ..ItemPatch::default()
            },
        )
        .await
        .unwrap();
        finish_update_item(
            &mut tx,
            &course.owner,
            update,
            AssignmentFacts::default(),
            &FileVerdict::default(),
        )
        .await
        .unwrap();

        // Draft item created after publish_module stays a draft.
        let draft_marked = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("DraftMarked"),
            None,
            None,
        )
        .await
        .unwrap();
        let draft_already_announced = create_item(
            &mut tx,
            &course.owner,
            rules(),
            course.module,
            title("DraftAnnounced"),
            None,
            None,
        )
        .await
        .unwrap();

        for item_id in [visible_marked.id, future_marked.id, draft_marked.id] {
            sqlx::query!(
                "INSERT INTO content.facts (item_id, student_id, marked_at) VALUES ($1, $2, now())",
                item_id,
                student_id
            )
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        sqlx::query!(
            "INSERT INTO content.facts (item_id, student_id, marked_at) VALUES ($1, $2, now())",
            visible_marked.id,
            outsider_id
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        let kept_announced = chrono::DateTime::from_timestamp(
            (Utc::now() - chrono::Duration::hours(3)).timestamp(),
            0,
        )
        .unwrap();
        sqlx::query!(
            "INSERT INTO content.facts (item_id, student_id, marked_at, completed_announced_at)
             VALUES ($1, $2, now(), $3)",
            draft_already_announced.id,
            student_id,
            kept_announced
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO content.facts (item_id, student_id, completed_at) VALUES ($1, $2, now())",
            none_empty.id,
            student_id
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO content.facts (item_id, student_id, completed_at, completed_announced_at)
             VALUES ($1, $2, now(), now())",
            none_announced.id,
            student_id
        )
        .execute(&mut *tx)
        .await
        .unwrap();

        rebuild_item_completions(&mut tx, &FactScope::Course(course_id))
            .await
            .unwrap();
        tx.commit().await.unwrap();

        // Active student + visible published item: completed_at and completed_announced_at stamped.
        let visible_row = sqlx::query!(
            "SELECT completed_at, completed_announced_at FROM content.facts
             WHERE item_id = $1 AND student_id = $2",
            visible_marked.id,
            student_id
        )
        .fetch_one(&course.pool)
        .await
        .unwrap();
        assert!(visible_row.completed_at.is_some());
        assert_eq!(visible_row.completed_announced_at, visible_row.completed_at);

        // Draft, future, and non-student rows: completed_at set, completed_announced_at left NULL.
        for (item_id, user_id, label) in [
            (draft_marked.id, student_id, "draft item"),
            (future_marked.id, student_id, "future item"),
            (visible_marked.id, outsider_id, "non-student"),
        ] {
            let row = sqlx::query!(
                "SELECT completed_at, completed_announced_at FROM content.facts
                 WHERE item_id = $1 AND student_id = $2",
                item_id,
                user_id
            )
            .fetch_one(&course.pool)
            .await
            .unwrap();
            assert!(
                row.completed_at.is_some(),
                "{label} should set completed_at"
            );
            assert!(
                row.completed_announced_at.is_none(),
                "{label} must not prematurely set completed_announced_at"
            );
        }

        // Already-set completed_announced_at on a now-draft item is preserved.
        let preserved = sqlx::query!(
            "SELECT completed_at, completed_announced_at FROM content.facts
             WHERE item_id = $1 AND student_id = $2",
            draft_already_announced.id,
            student_id
        )
        .fetch_one(&course.pool)
        .await
        .unwrap();
        assert!(preserved.completed_at.is_some());
        assert_eq!(preserved.completed_announced_at, Some(kept_announced));

        assert!(
            fact(&course.pool, none_empty.id, student_id)
                .await
                .is_none()
        );

        let kept_row = sqlx::query!(
            "SELECT completed_at, completed_announced_at FROM content.facts
             WHERE item_id = $1 AND student_id = $2",
            none_announced.id,
            student_id
        )
        .fetch_one(&course.pool)
        .await
        .unwrap();
        assert!(kept_row.completed_at.is_none());
        assert!(kept_row.completed_announced_at.is_some());

        let events = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM events.outbox WHERE type = 'activity.completed'"#
        )
        .fetch_one(&course.pool)
        .await
        .unwrap();
        assert_eq!(events, 0);
    })
    .await;
}
