//! ADR-0093: `content.facts`, the copy of what a student did that the access rules read. The
//! subscribers of `submission.submitted` and `grade.publication_changed` keep it up to date in the
//! transaction of the change, and `learning::rebuild_facts` makes it again from the sources.

mod common;

use ::access::test_support::Role;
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
    course: Uuid,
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
    let (course, module) = env.course(&teacher, &[&student]).await;
    World {
        env,
        state,
        teacher,
        student,
        course,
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
        learning::rebuild_facts(&mut tx, w.state.config.institution.grading_scale, None)
            .await
            .unwrap();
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

        learning::rebuild_facts(
            &mut tx,
            w.state.config.institution.grading_scale,
            Some(course),
        )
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

type CompletionFactState = (
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    Option<String>,
);

impl World {
    async fn unmark(&self, item: Uuid) {
        self.go(
            &self.student,
            "DELETE",
            &format!("/items/{item}/completion"),
            None,
            204,
        )
        .await;
    }

    async fn is_locked(&self, item: Uuid) -> bool {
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
        !seen["standing"]["locked"]
            .as_array()
            .expect("locked array")
            .is_empty()
    }

    async fn outbox_count(&self, kind: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM events.outbox WHERE type = $1")
            .bind(kind)
            .fetch_one(&self.env.pool)
            .await
            .unwrap()
    }

    async fn completion_state(&self, item: Uuid) -> Option<CompletionFactState> {
        let row = sqlx::query(
            "SELECT marked_at, completed_at, completed_announced_at, published_score::text AS score
             FROM content.facts
             WHERE item_id = $1 AND student_id = $2",
        )
        .bind(item)
        .bind(self.student.id)
        .fetch_optional(&self.env.pool)
        .await
        .unwrap()?;
        Some((
            row.get("marked_at"),
            row.get("completed_at"),
            row.get("completed_announced_at"),
            row.get("score"),
        ))
    }

    async fn create_assignment_with_policy(
        &self,
        module_id: Uuid,
        assignment: Value,
        policy: Value,
        publish: bool,
        publish_at: Option<DateTime<Utc>>,
    ) -> Uuid {
        let id = id_of(
            &self
                .env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/modules/{module_id}/items"),
                    Some(json!({
                        "kind": "assignment",
                        "title": "PolicyTask",
                        "assignment": assignment,
                        "completion_policy": policy,
                    })),
                    201,
                )
                .await,
        );
        if let Some(at) = publish_at {
            self.go(
                &self.teacher,
                "PATCH",
                &format!("/items/{id}"),
                Some(json!({ "publish_at": at.to_rfc3339() })),
                200,
            )
            .await;
        }
        if publish {
            self.go(
                &self.teacher,
                "POST",
                &format!("/items/{id}/publish"),
                None,
                200,
            )
            .await;
        }
        id
    }
}

#[tokio::test]
async fn mark_unmark_remark_emits_activity_completed_only_once() {
    db_test(async |pool| {
        let w = world(pool).await;
        let lec = w.lecture().await;
        assert_eq!(w.outbox_count("activity.completed").await, 0);

        // First mark completes and emits activity.completed once.
        w.mark(lec).await;
        assert!(w.is_done(lec).await);
        let (marked, completed, announced, _) = w.completion_state(lec).await.unwrap();
        assert!(marked.is_some());
        assert!(completed.is_some());
        let first_announced = announced.expect("completed_announced_at set on first completion");
        assert_eq!(w.outbox_count("activity.completed").await, 1);
        let outbox_row = sqlx::query(
            "SELECT version, payload FROM events.outbox WHERE type = 'activity.completed'",
        )
        .fetch_one(&w.env.pool)
        .await
        .unwrap();
        assert_eq!(outbox_row.get::<i32, _>("version"), 1);
        assert_eq!(
            outbox_row.get::<Value, _>("payload"),
            json!({
                "course_id": w.course,
                "item_id": lec,
                "student_id": w.student.id,
            })
        );

        // Unmarking clears marked_at and completed_at, but preserves completed_announced_at and row.
        w.unmark(lec).await;
        assert!(!w.is_done(lec).await);
        let (marked, completed, announced, _) = w
            .completion_state(lec)
            .await
            .expect("facts row retained when completed_announced_at is set");
        assert!(marked.is_none());
        assert!(completed.is_none());
        assert_eq!(announced, Some(first_announced));
        assert_eq!(w.outbox_count("activity.completed").await, 1);

        // Re-marking restores completed_at without emitting a second activity.completed.
        w.mark(lec).await;
        assert!(w.is_done(lec).await);
        let (marked, completed, announced, _) = w.completion_state(lec).await.unwrap();
        assert!(marked.is_some());
        assert!(completed.is_some());
        assert_eq!(announced, Some(first_announced));
        assert_eq!(w.outbox_count("activity.completed").await, 1);
    })
    .await;
}

#[tokio::test]
async fn score_at_least_grade_retract_re_locks_and_clears_completed_at_without_re_emitting() {
    db_test(async |pool| {
        let w = world(pool).await;
        let task = w
            .create_assignment_with_policy(
                w.module,
                json!({"type": "no_submission", "max_points": "10"}),
                json!({"kind": "score_at_least", "points": "8"}),
                true,
                None,
            )
            .await;
        let dependent = w.lecture().await;
        w.go(
            &w.teacher,
            "PATCH",
            &format!("/items/{dependent}"),
            Some(json!({"access_rule": {"all": [{"kind": "completed", "item_id": task}]}})),
            200,
        )
        .await;
        assert!(!w.is_done(task).await);
        assert!(w.is_locked(dependent).await);

        // Score below threshold: not completed, dependent stays locked, nothing emitted.
        w.grade(task, Some("7")).await;
        assert!(!w.is_done(task).await);
        assert!(w.is_locked(dependent).await);
        let (_, completed, announced, score) = w.completion_state(task).await.unwrap();
        assert_eq!(score.as_deref(), Some("7.00"));
        assert!(completed.is_none());
        assert!(announced.is_none());
        assert_eq!(w.outbox_count("activity.completed").await, 0);

        // Score meeting threshold: completed, dependent unlocked, activity.completed emitted once.
        w.grade(task, Some("8")).await;
        assert!(w.is_done(task).await);
        assert!(!w.is_locked(dependent).await);
        let (_, completed, announced, _) = w.completion_state(task).await.unwrap();
        assert!(completed.is_some());
        let first_announced = announced.expect("completed_announced_at set");
        assert_eq!(w.outbox_count("activity.completed").await, 1);

        // Lowering grade below threshold clears completed_at and re-locks dependent while preserving announced_at.
        w.grade(task, Some("7.5")).await;
        assert!(!w.is_done(task).await);
        assert!(w.is_locked(dependent).await);
        let (_, completed, announced, score) = w.completion_state(task).await.unwrap();
        assert_eq!(score.as_deref(), Some("7.50"));
        assert!(completed.is_none());
        assert_eq!(announced, Some(first_announced));
        assert_eq!(w.outbox_count("activity.completed").await, 1);

        // Re-publishing passing grade sets completed_at and unlocks without re-emitting.
        w.grade(task, Some("9")).await;
        assert!(w.is_done(task).await);
        assert!(!w.is_locked(dependent).await);
        let (_, completed, announced, _) = w.completion_state(task).await.unwrap();
        assert!(completed.is_some());
        assert_eq!(announced, Some(first_announced));
        assert_eq!(w.outbox_count("activity.completed").await, 1);

        // Retracting grade completely clears score and completed_at, keeps row + announced_at, re-locks dependent.
        w.grade(task, None).await;
        assert!(!w.is_done(task).await);
        assert!(w.is_locked(dependent).await);
        let (_, completed, announced, score) = w
            .completion_state(task)
            .await
            .expect("row retained for completed_announced_at");
        assert!(score.is_none());
        assert!(completed.is_none());
        assert_eq!(announced, Some(first_announced));
        assert_eq!(w.outbox_count("activity.completed").await, 1);

        // Re-publishing passing grade after retraction unlocks without duplicate emission.
        w.grade(task, Some("8.5")).await;
        assert!(w.is_done(task).await);
        assert!(!w.is_locked(dependent).await);
        let (_, completed, announced, _) = w.completion_state(task).await.unwrap();
        assert!(completed.is_some());
        assert_eq!(announced, Some(first_announced));
        assert_eq!(w.outbox_count("activity.completed").await, 1);
    })
    .await;
}

#[tokio::test]
async fn draft_or_future_item_grade_does_not_emit_activity_completed() {
    db_test(async |pool| {
        let w = world(pool).await;
        let future = Utc::now() + Duration::days(1);

        // Draft item graded.
        let draft_item = w
            .create_assignment_with_policy(
                w.module,
                json!({"type": "no_submission", "max_points": "10"}),
                json!({"kind": "graded"}),
                false,
                None,
            )
            .await;
        w.grade(draft_item, Some("9")).await;
        let (_, completed, announced, _) = w.completion_state(draft_item).await.unwrap();
        assert!(completed.is_some());
        assert!(
            announced.is_none(),
            "draft item must not set completed_announced_at"
        );
        assert_eq!(w.outbox_count("activity.completed").await, 0);

        // Future-scheduled published item graded.
        let future_item = w
            .create_assignment_with_policy(
                w.module,
                json!({"type": "no_submission", "max_points": "10"}),
                json!({"kind": "graded"}),
                true,
                Some(future),
            )
            .await;
        w.grade(future_item, Some("9")).await;
        let (_, completed, announced, _) = w.completion_state(future_item).await.unwrap();
        assert!(completed.is_some());
        assert!(
            announced.is_none(),
            "future-scheduled item must not set completed_announced_at"
        );
        assert_eq!(w.outbox_count("activity.completed").await, 0);

        // Published item inside a future-scheduled module graded.
        let future_mod = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{}/modules", w.course),
                    Some(json!({"title": "FutureMod"})),
                    201,
                )
                .await,
        );
        w.go(
            &w.teacher,
            "PATCH",
            &format!("/modules/{future_mod}"),
            Some(json!({"publish_at": future.to_rfc3339()})),
            200,
        )
        .await;
        w.go(
            &w.teacher,
            "POST",
            &format!("/modules/{future_mod}/publish"),
            Some(json!({"cascade": true})),
            200,
        )
        .await;
        let in_future_mod = w
            .create_assignment_with_policy(
                future_mod,
                json!({"type": "no_submission", "max_points": "10"}),
                json!({"kind": "graded"}),
                true,
                None,
            )
            .await;
        w.grade(in_future_mod, Some("9")).await;
        let (_, completed, announced, _) = w.completion_state(in_future_mod).await.unwrap();
        assert!(completed.is_some());
        assert!(
            announced.is_none(),
            "item in future module must not set completed_announced_at"
        );
        assert_eq!(w.outbox_count("activity.completed").await, 0);

        // Published item inside a draft course graded.
        let draft_course = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    "/courses",
                    Some(json!({"title": "DraftCourse"})),
                    201,
                )
                .await,
        );
        w.go(
            &w.teacher,
            "PUT",
            &format!("/courses/{draft_course}/members/{}", w.student.id),
            Some(json!({"role": "student"})),
            200,
        )
        .await;
        let draft_course_mod = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{draft_course}/modules"),
                    Some(json!({"title": "M"})),
                    201,
                )
                .await,
        );
        w.go(
            &w.teacher,
            "POST",
            &format!("/modules/{draft_course_mod}/publish"),
            Some(json!({"cascade": true})),
            200,
        )
        .await;
        let in_draft_course = w
            .create_assignment_with_policy(
                draft_course_mod,
                json!({"type": "no_submission", "max_points": "10"}),
                json!({"kind": "graded"}),
                true,
                None,
            )
            .await;
        w.grade(in_draft_course, Some("9")).await;
        let (_, completed, announced, _) = w.completion_state(in_draft_course).await.unwrap();
        assert!(completed.is_some());
        assert!(
            announced.is_none(),
            "item in draft course must not set completed_announced_at"
        );
        assert_eq!(w.outbox_count("activity.completed").await, 0);
    })
    .await;
}

#[tokio::test]
async fn rebuild_facts_restores_completed_at_without_emitting_events() {
    db_test(async |pool| {
        let w = world(pool).await;
        let future = Utc::now() + Duration::days(1);
        let lec = w.lecture().await;
        let scheduled_after_complete = w.lecture().await;
        let text_task = w.task().await;
        let passing = w
            .create_assignment_with_policy(
                w.module,
                json!({"type": "no_submission", "max_points": "10"}),
                json!({"kind": "score_at_least", "points": "8"}),
                true,
                None,
            )
            .await;
        let failing = w
            .create_assignment_with_policy(
                w.module,
                json!({"type": "no_submission", "max_points": "10"}),
                json!({"kind": "score_at_least", "points": "8"}),
                true,
                None,
            )
            .await;
        let draft_task = w
            .create_assignment_with_policy(
                w.module,
                json!({"type": "no_submission", "max_points": "10"}),
                json!({"kind": "graded"}),
                false,
                None,
            )
            .await;
        let future_task = w
            .create_assignment_with_policy(
                w.module,
                json!({"type": "no_submission", "max_points": "10"}),
                json!({"kind": "graded"}),
                true,
                Some(future),
            )
            .await;

        w.mark(lec).await;
        w.mark(scheduled_after_complete).await;
        let (_, _, previously_announced, _) =
            w.completion_state(scheduled_after_complete).await.unwrap();
        let previously_announced =
            previously_announced.expect("visible mark set completed_announced_at");
        // Move publish_at to the future after completion was already announced.
        w.go(
            &w.teacher,
            "PATCH",
            &format!("/items/{scheduled_after_complete}"),
            Some(json!({"publish_at": future.to_rfc3339()})),
            200,
        )
        .await;

        w.submit(text_task).await;
        w.grade(passing, Some("9")).await;
        w.grade(failing, Some("6")).await;
        w.grade(draft_task, Some("9")).await;
        w.grade(future_task, Some("9")).await;
        assert_eq!(w.outbox_count("activity.completed").await, 4);

        // Simulate missing/stale completion state while keeping marked_at on lectures.
        sqlx::query("DELETE FROM content.facts WHERE item_id NOT IN ($1, $2)")
            .bind(lec)
            .bind(scheduled_after_complete)
            .execute(&w.env.pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE content.facts
             SET completed_at = NULL, completed_announced_at = NULL
             WHERE item_id = $1 AND student_id = $2",
        )
        .bind(lec)
        .bind(w.student.id)
        .execute(&w.env.pool)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE content.facts
             SET completed_at = NULL
             WHERE item_id = $1 AND student_id = $2",
        )
        .bind(scheduled_after_complete)
        .bind(w.student.id)
        .execute(&w.env.pool)
        .await
        .unwrap();

        let mut tx = w.env.pool.begin().await.unwrap();
        learning::rebuild_facts(
            &mut tx,
            w.state.config.institution.grading_scale,
            Some(w.course),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        for item in [lec, text_task, passing] {
            let (_, completed, announced, _) = w
                .completion_state(item)
                .await
                .expect("completed item fact restored");
            assert!(completed.is_some(), "item {item} should have completed_at");
            assert_eq!(
                announced, completed,
                "item {item} should have completed_announced_at silently stamped"
            );
        }

        // Invisible draft/future items restore completed_at while leaving completed_announced_at NULL.
        for (item, label) in [(draft_task, "draft"), (future_task, "future")] {
            let (_, completed, announced, _) = w
                .completion_state(item)
                .await
                .expect("invisible completed item fact restored");
            assert!(completed.is_some(), "{label} item should have completed_at");
            assert!(
                announced.is_none(),
                "{label} item must not burn completed_announced_at on rebuild"
            );
        }

        // Pre-existing completed_announced_at on a now-future item is preserved.
        let (_, completed, announced, _) =
            w.completion_state(scheduled_after_complete).await.unwrap();
        assert!(completed.is_some());
        assert_eq!(announced, Some(previously_announced));

        let (_, completed, announced, score) = w
            .completion_state(failing)
            .await
            .expect("failing item source fact restored");
        assert_eq!(score.as_deref(), Some("6.00"));
        assert!(completed.is_none());
        assert!(announced.is_none());

        assert_eq!(
            w.outbox_count("activity.completed").await,
            4,
            "rebuild_facts must not emit activity.completed"
        );

        // Subsequent unmark + re-mark must still not emit because completed_announced_at was stamped.
        w.unmark(lec).await;
        w.mark(lec).await;
        assert_eq!(w.outbox_count("activity.completed").await, 4);
    })
    .await;
}

#[tokio::test]
async fn delete_completion_enforces_marked_policy_with_409() {
    db_test(async |pool| {
        let w = world(pool).await;
        let marked_assign = w
            .create_assignment_with_policy(
                w.module,
                json!({"type": "no_submission", "max_points": "10"}),
                json!({"kind": "marked"}),
                true,
                None,
            )
            .await;
        let none_lec = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/modules/{}/items", w.module),
                    Some(json!({
                        "title": "OptionalRead",
                        "body": essay("optional"),
                        "completion_policy": {"kind": "none"},
                    })),
                    201,
                )
                .await,
        );
        w.go(
            &w.teacher,
            "POST",
            &format!("/items/{none_lec}/publish"),
            None,
            200,
        )
        .await;
        let submitted_assign = w.task().await;
        let graded_assign = w
            .create_assignment_with_policy(
                w.module,
                json!({"type": "no_submission", "max_points": "10"}),
                json!({"kind": "graded"}),
                true,
                None,
            )
            .await;
        let score_assign = w
            .create_assignment_with_policy(
                w.module,
                json!({"type": "no_submission", "max_points": "10"}),
                json!({"kind": "score_at_least", "points": "5"}),
                true,
                None,
            )
            .await;

        w.mark(marked_assign).await;
        assert!(w.is_done(marked_assign).await);
        w.unmark(marked_assign).await;
        assert!(!w.is_done(marked_assign).await);

        w.submit(submitted_assign).await;
        w.grade(graded_assign, Some("8")).await;
        w.grade(score_assign, Some("6")).await;

        for item in [none_lec, submitted_assign, graded_assign, score_assign] {
            let resp = w
                .env
                .call(
                    "DELETE",
                    &w.student.token,
                    &format!("/items/{item}/completion"),
                    None,
                )
                .await;
            assert_eq!(
                resp.problem(409).detail.as_deref(),
                Some("this item is not completed by marking done")
            );
        }

        assert!(!w.is_done(none_lec).await);
        assert!(w.is_done(submitted_assign).await);
        assert!(w.is_done(graded_assign).await);
        assert!(w.is_done(score_assign).await);
    })
    .await;
}
