//! ADR-0093: `content.facts`, the copy of what a student did that the access rules read. The
//! subscribers of `submission.submitted` and `grade.publication_changed` keep it up to date in the
//! transaction of the change, and `learning::rebuild_facts` makes it again from the sources.

mod common;

use ::common::Role;
use chrono::{DateTime, Duration, Utc};
use common::{Account, Env, bare_db_test, db_test, essay, id_of, spawn_app, test_settings};
use content::{FactScope, SourceFact, replace_source_facts};
use learning::schedule::tick;
use serde_json::{Value, json};
use server::app::AppState;
use sqlx::{PgPool, Row as _};
use uuid::Uuid;

struct World {
    env: Env,
    state: AppState,
    teacher: Account,
    student: Account,
    module: Uuid,
}

async fn world(pool: PgPool) -> World {
    let (base, state) = spawn_app(pool.clone(), test_settings()).await;
    let env = Env {
        http: common::Http::new(&base),
        pool,
        base,
    };
    let teacher = env.user("teacher@x.edu", Role::Teacher).await;
    let student = env.user("student@x.edu", Role::Student).await;
    let (_, module) = env.course(&teacher, &[&student]).await;
    World {
        env,
        state,
        teacher,
        student,
        module,
    }
}

type Row = (Uuid, Option<DateTime<Utc>>, Option<String>, bool);

impl World {
    async fn task(&self) -> Uuid {
        self.env.assignment(&self.teacher, self.module, "10").await
    }

    async fn go(&self, who: &Account, method: &str, path: &str, body: Option<Value>, ok: u16) {
        self.env.ok(method, &who.token, path, body, ok).await;
    }

    /// The student saves a text answer and submits it.
    async fn submit(&self, assignment: Uuid) {
        self.go(
            &self.student,
            "PUT",
            &format!("/assignments/{assignment}/submission/draft"),
            Some(json!({"content": essay("answer")})),
            200,
        )
        .await;
        self.go(
            &self.student,
            "POST",
            &format!("/assignments/{assignment}/submission/submit"),
            None,
            201,
        )
        .await;
    }

    /// A published text item.
    async fn lecture(&self) -> Uuid {
        let item = id_of(
            &self
                .env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/modules/{}/items", self.module),
                    Some(json!({"kind": "text", "title": "L", "body": essay("read")})),
                    201,
                )
                .await,
        );
        self.go(
            &self.teacher,
            "POST",
            &format!("/items/{item}/publish"),
            None,
            200,
        )
        .await;
        item
    }

    /// The student marks a text item done.
    async fn mark(&self, item: Uuid) {
        self.go(
            &self.student,
            "PUT",
            &format!("/items/{item}/completion"),
            None,
            204,
        )
        .await;
    }

    /// The teacher saves a draft grade; `None` clears it.
    async fn draft(&self, assignment: Uuid, points: Option<&str>) {
        self.go(
            &self.teacher,
            "PUT",
            &format!("/assignments/{assignment}/grades/{}", self.student.id),
            Some(json!({"score": points, "feedback": null})),
            200,
        )
        .await;
    }

    async fn publish_grades(&self, assignment: Uuid) {
        self.go(
            &self.teacher,
            "POST",
            &format!("/assignments/{assignment}/grades/publish"),
            Some(json!({"students": "all"})),
            200,
        )
        .await;
    }

    async fn grade(&self, assignment: Uuid, points: Option<&str>) {
        self.draft(assignment, points).await;
        self.publish_grades(assignment).await;
    }

    /// The student's row for the item: first submit, published score, whether it is marked.
    async fn fact(&self, item: Uuid) -> Option<(Option<DateTime<Utc>>, Option<String>, bool)> {
        sqlx::query!(
            r#"SELECT submitted_at, published_score::text AS score, marked_at IS NOT NULL AS "marked!"
               FROM content.facts WHERE item_id = $1 AND student_id = $2"#,
            item,
            self.student.id
        )
        .fetch_optional(&self.env.pool)
        .await
        .unwrap()
        .map(|row| (row.submitted_at, row.score, row.marked))
    }

    /// Every row, in a fixed order.
    async fn snapshot(&self) -> Vec<Row> {
        sqlx::query!(
            r#"SELECT item_id, submitted_at, published_score::text AS score,
                      marked_at IS NOT NULL AS "marked!"
               FROM content.facts ORDER BY item_id, student_id"#
        )
        .fetch_all(&self.env.pool)
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.item_id, row.submitted_at, row.score, row.marked))
        .collect()
    }

    async fn first_attempt_at(&self, assignment: Uuid) -> DateTime<Utc> {
        sqlx::query_scalar!(
            r#"SELECT submitted_at AS "at!" FROM assessment.submissions
               WHERE assignment_id = $1 AND student_id = $2 AND attempt = 1"#,
            assignment,
            self.student.id
        )
        .fetch_one(&self.env.pool)
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn a_submit_sets_the_first_time_and_a_later_attempt_keeps_it() {
    db_test(async |pool| {
        let w = world(pool).await;
        let task = w.task().await;
        assert_eq!(w.fact(task).await, None);

        w.submit(task).await;
        let (first, score, marked) = w.fact(task).await.unwrap();
        assert_eq!(first, Some(w.first_attempt_at(task).await));
        assert_eq!((score, marked), (None, false));

        w.submit(task).await;
        assert_eq!(
            w.fact(task).await.unwrap().0,
            first,
            "the first attempt counts"
        );
    })
    .await;
}

#[tokio::test]
async fn publishing_a_grade_sets_the_score_and_publishing_again_changes_it() {
    db_test(async |pool| {
        let w = world(pool).await;
        let task = w.task().await;

        w.grade(task, Some("7")).await;
        assert_eq!(w.fact(task).await.unwrap().1.as_deref(), Some("7.00"));

        w.grade(task, Some("9.5")).await;
        assert_eq!(w.fact(task).await.unwrap().1.as_deref(), Some("9.50"));
    })
    .await;
}

#[tokio::test]
async fn taking_a_grade_back_clears_the_score_and_keeps_the_submit() {
    db_test(async |pool| {
        let w = world(pool).await;
        let task = w.task().await;
        w.submit(task).await;
        w.grade(task, Some("7")).await;
        let events = async |kind: &str| {
            sqlx::query_scalar!(
                r#"SELECT count(*) AS "n!" FROM events.outbox WHERE type = $1"#,
                kind
            )
            .fetch_one(&w.env.pool)
            .await
            .unwrap()
        };
        let (changed, published) = (
            events("grade.publication_changed").await,
            events("grade.published").await,
        );

        w.grade(task, None).await;

        let (submitted, score, _) = w.fact(task).await.unwrap();
        assert!(submitted.is_some());
        assert_eq!(score, None);
        // The facts heard of it; the plugins were told nothing, as there is no value to tell.
        assert_eq!(events("grade.publication_changed").await, changed + 1);
        assert_eq!(events("grade.published").await, published);
    })
    .await;
}

#[tokio::test]
async fn a_draft_grade_never_reaches_the_facts() {
    db_test(async |pool| {
        let w = world(pool).await;
        let task = w.task().await;

        w.draft(task, Some("8")).await;

        assert_eq!(w.fact(task).await, None, "a draft is not published");
        let columns: Vec<String> = sqlx::query_scalar!(
            r#"SELECT column_name AS "name!" FROM information_schema.columns
               WHERE table_schema = 'content' AND table_name = 'facts'"#
        )
        .fetch_all(&w.env.pool)
        .await
        .unwrap();
        assert!(
            columns.iter().all(|name| !name.contains("draft")),
            "{columns:?}"
        );
    })
    .await;
}

#[tokio::test]
async fn a_draft_submitted_by_the_scheduler_leaves_the_same_fact_as_a_student_submit() {
    db_test(async |pool| {
        let w = world(pool).await;
        let due = Utc::now() + Duration::hours(1);
        let task = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/modules/{}/items", w.module),
                    Some(json!({"kind": "assignment", "title": "A", "assignment": {
                        "type": "text", "max_points": "10",
                        "due_at": due.to_rfc3339(), "on_deadline": "auto_submit",
                        "accept_late": false}})),
                    201,
                )
                .await,
        );
        w.go(
            &w.teacher,
            "POST",
            &format!("/items/{task}/publish"),
            None,
            200,
        )
        .await;
        w.go(
            &w.student,
            "PUT",
            &format!("/assignments/{task}/submission/draft"),
            Some(json!({"content": essay("unfinished")})),
            200,
        )
        .await;

        tick(
            &w.state.db,
            &w.state.learning.editor,
            due + Duration::seconds(1),
        )
        .await
        .expect("a tick");

        let (submitted, _, _) = w
            .fact(task)
            .await
            .expect("the scheduler's submit left a fact");
        assert_eq!(submitted, Some(w.first_attempt_at(task).await));
    })
    .await;
}

#[tokio::test]
async fn a_rebuild_makes_the_rows_the_events_made() {
    db_test(async |pool| {
        let w = world(pool).await;
        let (first, second) = (w.task().await, w.task().await);
        let lecture = w.lecture().await;
        w.submit(first).await;
        w.grade(first, Some("7")).await;
        w.submit(second).await;
        w.grade(second, Some("5")).await;
        w.grade(second, None).await;
        w.mark(lecture).await;
        let made = w.snapshot().await;
        assert_eq!(made.len(), 3);

        let mut conn = w.env.pool.acquire().await.unwrap();
        replace_source_facts(&mut conn, &FactScope::All, &[])
            .await
            .unwrap();
        assert_ne!(w.snapshot().await, made, "the wipe took the source columns");
        let mut tx = w.env.pool.begin().await.unwrap();
        learning::rebuild_facts(&mut tx, None).await.unwrap();
        tx.commit().await.unwrap();

        assert_eq!(w.snapshot().await, made);
    })
    .await;
}

#[tokio::test]
async fn a_rebuild_of_a_course_keeps_the_marks() {
    db_test(async |pool| {
        let w = world(pool).await;
        let lecture = w.lecture().await;
        w.mark(lecture).await;
        let course =
            sqlx::query_scalar!("SELECT course_id FROM content.items WHERE id = $1", lecture)
                .fetch_one(&w.env.pool)
                .await
                .unwrap();
        let before = w.fact(lecture).await.unwrap();
        let mut tx = w.env.pool.begin().await.unwrap();

        learning::rebuild_facts(&mut tx, Some(course))
            .await
            .unwrap();
        tx.commit().await.unwrap();

        assert!(before.2, "the student marked it");
        assert_eq!(
            w.fact(lecture).await,
            Some(before),
            "the rebuild left the mark"
        );
    })
    .await;
}

#[tokio::test]
async fn two_transactions_for_one_pair_do_not_overwrite_each_other() {
    db_test(async |pool| {
        let w = world(pool).await;
        let task = w.task().await;
        w.submit(task).await;
        w.draft(task, Some("8")).await;
        let scope = FactScope::Pair {
            item_id: task,
            student_id: w.student.id,
        };

        // One transaction takes the pair and, still holding it, publishes the grade.
        let mut holder = w.env.pool.begin().await.unwrap();
        content::lock_facts(&mut holder, &scope).await.unwrap();
        sqlx::query!(
            "UPDATE gradebook.grades SET published_score = draft_score,
                    published_by = $3, published_at = now()
             WHERE assignment_id = $1 AND student_id = $2",
            task,
            w.student.id,
            w.teacher.id
        )
        .execute(&mut *holder)
        .await
        .unwrap();

        // A second one, for the same pair, has to wait for it, and then reads what it committed.
        let pool = w.env.pool.clone();
        let waiting = tokio::spawn(async move {
            let mut tx = pool.begin().await.unwrap();
            learning::facts::sync(&mut tx, scope).await.unwrap();
            tx.commit().await.unwrap();
        });
        test_support::wait_until_blocked(&w.env.pool, &waiting).await;
        holder.commit().await.unwrap();
        waiting.await.unwrap();

        let (submitted, score, _) = w.fact(task).await.unwrap();
        assert!(submitted.is_some());
        assert_eq!(score.as_deref(), Some("8.00"));
    })
    .await;
}

impl World {
    /// A published assignment of the given type.
    async fn made(&self, assignment: Value) -> Uuid {
        let item = id_of(
            &self
                .env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/modules/{}/items", self.module),
                    Some(json!({"kind": "assignment", "title": "A", "assignment": assignment})),
                    201,
                )
                .await,
        );
        self.go(
            &self.teacher,
            "POST",
            &format!("/items/{item}/publish"),
            None,
            200,
        )
        .await;
        item
    }

    /// Writes the student's row for the item as the sources would have it, with nothing else.
    async fn row(&self, item: Uuid, submitted: bool, score: Option<&str>) {
        let mut conn = self.env.pool.acquire().await.unwrap();
        let fact = SourceFact {
            item_id: item,
            student_id: self.student.id,
            submitted_at: submitted.then(Utc::now),
            published_score: score.map(|score| score.parse().unwrap()),
        };
        replace_source_facts(&mut conn, &FactScope::All, &[fact])
            .await
            .unwrap();
    }

    /// Whether the course tells the student the item is done.
    async fn is_done(&self, item: Uuid) -> bool {
        let seen = self
            .env
            .ok(
                "GET",
                &self.student.token,
                &format!("/items/{item}"),
                None,
                200,
            )
            .await;
        seen["standing"]["done"] == json!(true)
    }
}

#[tokio::test]
async fn a_no_submission_assignment_is_done_only_when_its_score_is_published() {
    db_test(async |pool| {
        let w = world(pool).await;
        let oral = w
            .made(json!({"type": "no_submission", "max_points": "5"}))
            .await;
        assert!(!w.is_done(oral).await);

        // A row that holds a submit and no score is not a grade.
        w.row(oral, true, None).await;
        assert!(!w.is_done(oral).await);

        w.row(oral, true, Some("4")).await;
        assert!(w.is_done(oral).await);
    })
    .await;
}

#[tokio::test]
async fn a_quiz_is_done_at_submit_before_grading() {
    db_test(async |pool| {
        let w = world(pool).await;
        let option = |id: &str| json!({"id": id, "content": essay(id)});
        let quiz = w
            .made(json!({"type": "quiz", "max_points": "1", "config": {
                "v": 1, "shuffle_questions": false, "show_correct": false,
                "questions": [{"id": "q1", "type": "single_choice", "points": "1",
                    "prompt": essay("which"), "options": [option("a"), option("b")],
                    "correct": ["a"]}]}}))
            .await;
        assert!(!w.is_done(quiz).await);

        w.row(quiz, true, None).await;

        assert!(w.is_done(quiz).await);
    })
    .await;
}

#[tokio::test]
async fn a_text_assignment_is_done_at_submit_and_a_text_item_when_marked() {
    db_test(async |pool| {
        let w = world(pool).await;
        let task = w.task().await;
        let lecture = w.lecture().await;
        assert!(!w.is_done(task).await && !w.is_done(lecture).await);

        w.submit(task).await;
        assert!(w.is_done(task).await);
        assert!(!w.is_done(lecture).await);

        w.mark(lecture).await;
        assert!(w.is_done(lecture).await);
    })
    .await;
}

#[tokio::test]
async fn a_source_fact_of_an_item_that_is_gone_is_skipped() {
    db_test(async |pool| {
        let w = world(pool).await;
        let mut conn = w.env.pool.acquire().await.unwrap();
        let ghost = SourceFact {
            item_id: Uuid::now_v7(),
            student_id: w.student.id,
            submitted_at: Some(Utc::now()),
            published_score: None,
        };

        replace_source_facts(&mut conn, &FactScope::All, &[ghost])
            .await
            .unwrap();

        assert!(w.snapshot().await.is_empty());
    })
    .await;
}

#[tokio::test]
async fn migration_59_backfills_policies_completion_and_fact_list() {
    bare_db_test(async |pool| {
        db::MIGRATOR.run_to(58, &pool).await.unwrap();

        let teacher = Uuid::now_v7();
        let student = Uuid::now_v7();
        for (id, email, role) in [
            (teacher, "t59@x.edu", "teacher"),
            (student, "s59@x.edu", "student"),
        ] {
            sqlx::query(
                "INSERT INTO auth.users (id, email, name, surname, role)
                 VALUES ($1, $2, 'Test', 'User', $3)",
            )
            .bind(id)
            .bind(email)
            .bind(role)
            .execute(&pool)
            .await
            .unwrap();
        }

        let pub_course = Uuid::now_v7();
        let archived_course = Uuid::now_v7();
        let draft_course = Uuid::now_v7();
        let template_course = Uuid::now_v7();
        for (id, kind, status) in [
            (pub_course, "regular", "published"),
            (archived_course, "regular", "archived"),
            (draft_course, "regular", "draft"),
            (template_course, "template", "published"),
        ] {
            sqlx::query(
                "INSERT INTO teaching.courses (id, kind, title, status, owner_id, created_by)
                 VALUES ($1, $2, 'Course', $3, $4, $4)",
            )
            .bind(id)
            .bind(kind)
            .bind(status)
            .bind(teacher)
            .execute(&pool)
            .await
            .unwrap();
        }

        let pub_mod = Uuid::now_v7();
        let sub_mod_pub = Uuid::now_v7();
        let draft_parent_mod = Uuid::now_v7();
        let sub_mod_under_draft = Uuid::now_v7();
        let future_mod = Uuid::now_v7();
        let archived_mod = Uuid::now_v7();
        let draft_course_mod = Uuid::now_v7();
        let template_mod = Uuid::now_v7();

        let future = Utc::now() + Duration::days(1);
        for (id, course_id, parent_id, pos, status, publish_at) in [
            (pub_mod, pub_course, None, 1, "published", None),
            (sub_mod_pub, pub_course, Some(pub_mod), 1, "published", None),
            (draft_parent_mod, pub_course, None, 2, "draft", None),
            (
                sub_mod_under_draft,
                pub_course,
                Some(draft_parent_mod),
                1,
                "published",
                None,
            ),
            (future_mod, pub_course, None, 3, "published", Some(future)),
            (archived_mod, archived_course, None, 1, "published", None),
            (draft_course_mod, draft_course, None, 1, "published", None),
            (template_mod, template_course, None, 1, "published", None),
        ] {
            sqlx::query(
                "INSERT INTO content.modules (id, course_id, parent_id, position, title, status, publish_at)
                 VALUES ($1, $2, $3, $4, 'Mod', $5, $6)",
            )
            .bind(id)
            .bind(course_id)
            .bind(parent_id)
            .bind(pos)
            .bind(status)
            .bind(publish_at)
            .execute(&pool)
            .await
            .unwrap();
        }

        let insert_item = |module_id: Uuid,
                           course_id: Uuid,
                           pos: i32,
                           kind: &'static str,
                           item_type: &'static str,
                           status: &'static str,
                           publish_at: Option<DateTime<Utc>>| {
            let pool = pool.clone();
            async move {
                let id = Uuid::now_v7();
                let body = json!({"v": 1});
                sqlx::query(
                    "INSERT INTO content.items
                         (id, module_id, course_id, position, kind, type, title, body, status, publish_at,
                          published_title, published_body, last_published_at)
                     VALUES ($1, $2, $3, $4, $5, $6, 'Item', $7, $8, $9,
                             CASE WHEN $8 = 'published' THEN 'Item' END,
                             CASE WHEN $8 = 'published' THEN $7 END,
                             CASE WHEN $8 = 'published' THEN now() END)",
                )
                .bind(id)
                .bind(module_id)
                .bind(course_id)
                .bind(pos)
                .bind(kind)
                .bind(item_type)
                .bind(&body)
                .bind(status)
                .bind(publish_at)
                .execute(&pool)
                .await
                .unwrap();
                if kind == "assignment" {
                    sqlx::query(
                        "INSERT INTO content.assignments (item_id, max_points) VALUES ($1, 10)",
                    )
                    .bind(id)
                    .execute(&pool)
                    .await
                    .unwrap();
                }
                id
            }
        };

        let res_marked = insert_item(pub_mod, pub_course, 1, "resource", "lecture", "published", None).await;
        let no_sub_graded = insert_item(pub_mod, pub_course, 2, "assignment", "no_submission", "published", None).await;
        let no_sub_unmet = insert_item(pub_mod, pub_course, 3, "assignment", "no_submission", "published", None).await;
        let text_submitted = insert_item(sub_mod_pub, pub_course, 1, "assignment", "text", "published", None).await;
        let text_future_item = insert_item(pub_mod, pub_course, 4, "assignment", "text", "published", Some(future)).await;
        let text_under_draft_parent = insert_item(sub_mod_under_draft, pub_course, 1, "assignment", "text", "published", None).await;
        let text_in_future_mod = insert_item(future_mod, pub_course, 1, "assignment", "text", "published", None).await;
        let res_archived = insert_item(archived_mod, archived_course, 1, "resource", "shared_file", "published", None).await;
        let res_draft_course = insert_item(draft_course_mod, draft_course, 1, "resource", "lecture", "published", None).await;
        let res_template = insert_item(template_mod, template_course, 1, "resource", "lecture", "published", None).await;
        let res_draft_item = insert_item(pub_mod, pub_course, 5, "resource", "lecture", "draft", None).await;

        let t1 = Utc::now() - Duration::hours(2);
        let t2 = Utc::now() - Duration::hours(1);
        for (item_id, submitted_at, score, marked_at) in [
            (res_marked, None, None, Some(t1)),
            (no_sub_graded, None, Some("8.00"), None),
            (no_sub_unmet, Some(t2), None, None),
            (text_submitted, Some(t2), None, None),
            (text_future_item, Some(t2), None, None),
            (text_under_draft_parent, Some(t2), None, None),
            (text_in_future_mod, Some(t2), None, None),
            (res_archived, None, None, Some(t1)),
            (res_draft_course, None, None, Some(t1)),
            (res_template, None, None, Some(t1)),
            (res_draft_item, None, None, Some(t1)),
        ] {
            sqlx::query(
                "INSERT INTO content.facts (item_id, student_id, submitted_at, published_score, marked_at)
                 VALUES ($1, $2, $3, $4::text::numeric, $5)",
            )
            .bind(item_id)
            .bind(student)
            .bind(submitted_at)
            .bind(score)
            .bind(marked_at)
            .execute(&pool)
            .await
            .unwrap();
        }

        // Apply migration 0059+.
        db::MIGRATOR.run(&pool).await.unwrap();
        db::ensure_migrated(&pool).await.unwrap();

        // Check item policies in content.item_list.
        for (item_id, expected_policy) in [
            (res_marked, "marked"),
            (no_sub_graded, "graded"),
            (no_sub_unmet, "graded"),
            (text_submitted, "submitted"),
        ] {
            let row = sqlx::query(
                "SELECT completion_policy, completion_min_score::text AS min_score
                 FROM content.item_list WHERE id = $1",
            )
            .bind(item_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(row.get::<String, _>("completion_policy"), expected_policy);
            assert_eq!(row.get::<Option<String>, _>("min_score"), None);
        }

        // Check facts backfill.
        let check_fact = |item_id: Uuid| {
            let pool = pool.clone();
            async move {
                let row = sqlx::query(
                    "SELECT completed_at, completed_announced_at
                     FROM content.facts WHERE item_id = $1 AND student_id = $2",
                )
                .bind(item_id)
                .bind(student)
                .fetch_one(&pool)
                .await
                .unwrap();
                (
                    row.get::<Option<DateTime<Utc>>, _>("completed_at"),
                    row.get::<Option<DateTime<Utc>>, _>("completed_announced_at"),
                )
            }
        };

        let (c, a) = check_fact(res_marked).await;
        assert!(c.is_some() && a == c, "visible marked item announced");
        let (c, a) = check_fact(no_sub_graded).await;
        assert!(c.is_some() && a == c, "visible graded no_submission announced");
        assert_eq!(check_fact(no_sub_unmet).await, (None, None), "ungraded no_submission is not completed");
        let (c, a) = check_fact(text_submitted).await;
        assert!(c.is_some() && a == c, "visible submitted item in published submodule announced");
        let (c, a) = check_fact(text_future_item).await;
        assert!(c.is_some() && a.is_none(), "future item completed but not announced");
        let (c, a) = check_fact(text_under_draft_parent).await;
        assert!(c.is_some() && a.is_none(), "item under draft parent module not announced");
        let (c, a) = check_fact(text_in_future_mod).await;
        assert!(c.is_some() && a.is_none(), "item in future module not announced");
        let (c, a) = check_fact(res_archived).await;
        assert!(c.is_some() && a == c, "archived regular course is announced");
        let (c, a) = check_fact(res_draft_course).await;
        assert!(c.is_some() && a.is_none(), "draft course not announced");
        let (c, a) = check_fact(res_template).await;
        assert!(c.is_some() && a.is_none(), "template course not announced");
        let (c, a) = check_fact(res_draft_item).await;
        assert!(c.is_some() && a.is_none(), "draft item not announced");

        // Check content.fact_list columns and rows.
        let view_cols: Vec<String> = sqlx::query_scalar(
            "SELECT column_name FROM information_schema.columns
             WHERE table_schema = 'content' AND table_name = 'fact_list'
             ORDER BY ordinal_position",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            view_cols,
            [
                "item_id",
                "student_id",
                "submitted_at",
                "published_score",
                "marked_at",
                "completed_at"
            ]
        );

        // Check constraints on content.items and content.facts.
        let bad_policy = sqlx::query(
            "UPDATE content.items SET completion_policy = 'bogus' WHERE id = $1",
        )
        .bind(res_marked)
        .execute(&pool)
        .await;
        assert!(bad_policy.is_err());

        let missing_min = sqlx::query(
            "UPDATE content.items SET completion_policy = 'score_at_least' WHERE id = $1",
        )
        .bind(no_sub_graded)
        .execute(&pool)
        .await;
        assert!(missing_min.is_err());

        let zero_min = sqlx::query(
            "UPDATE content.items SET completion_policy = 'score_at_least', completion_min_score = 0 WHERE id = $1",
        )
        .bind(no_sub_graded)
        .execute(&pool)
        .await;
        assert!(zero_min.is_err());

        let unexpected_min = sqlx::query(
            "UPDATE content.items SET completion_min_score = 5 WHERE id = $1",
        )
        .bind(res_marked)
        .execute(&pool)
        .await;
        assert!(unexpected_min.is_err());

        sqlx::query(
            "UPDATE content.items SET completion_policy = 'score_at_least', completion_min_score = 5.50 WHERE id = $1",
        )
        .bind(no_sub_graded)
        .execute(&pool)
        .await
        .unwrap();

        // Check facts_check allows a row holding only completed_announced_at, and rejects an empty row.
        let other_item = insert_item(pub_mod, pub_course, 6, "resource", "lecture", "published", None).await;
        sqlx::query(
            "INSERT INTO content.facts (item_id, student_id, completed_announced_at)
             VALUES ($1, $2, now())",
        )
        .bind(other_item)
        .bind(student)
        .execute(&pool)
        .await
        .unwrap();

        let empty_fact = sqlx::query(
            "UPDATE content.facts SET completed_announced_at = NULL WHERE item_id = $1 AND student_id = $2",
        )
        .bind(other_item)
        .bind(student)
        .execute(&pool)
        .await;
        assert!(empty_fact.is_err());
    })
    .await;
}
