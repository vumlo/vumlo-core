//! End-to-end integration tests for Stage 2 course completion and progress endpoints (ADR-0099).

mod common;

use ::access::test_support::Role;
use chrono::{DateTime, Duration, Utc};
use common::{Account, Env, db_test, essay, id_of, spawn_app, test_settings};
use serde_json::{Value, json};
use server::app::AppState;
use sqlx::{PgPool, Row as _};
use uuid::Uuid;
use vumlo_config::GradingScale;

struct World {
    env: Env,
    state: AppState,
    admin: Account,
    teacher: Account,
    student: Account,
    course: Uuid,
    module: Uuid,
}

async fn world_with(pool: PgPool, scale: GradingScale) -> World {
    let mut settings = test_settings();
    settings.institution.grading_scale = scale;
    let (base, state) = spawn_app(pool.clone(), settings).await;
    let env = Env {
        http: common::Http::new(&base),
        pool,
        base,
    };
    let admin = env.user("admin@x.edu", Role::Admin).await;
    let teacher = env.user("teacher@x.edu", Role::Teacher).await;
    let student = env.user("student@x.edu", Role::Student).await;
    let (course, module) = env.course(&teacher, &[&student]).await;
    World {
        env,
        state,
        admin,
        teacher,
        student,
        course,
        module,
    }
}

async fn world(pool: PgPool) -> World {
    world_with(pool, GradingScale::Hundred).await
}

impl World {
    async fn lecture_with_policy(
        &self,
        module_id: Uuid,
        policy: Option<Value>,
        publish: bool,
    ) -> Uuid {
        let mut body = json!({
            "kind": "text",
            "title": "Lecture",
            "body": essay("content"),
        });
        if let Some(policy) = policy {
            body["completion_policy"] = policy;
        }
        let id = id_of(
            &self
                .env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/modules/{module_id}/items"),
                    Some(body),
                    201,
                )
                .await,
        );
        if publish {
            self.env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/items/{id}/publish"),
                    None,
                    200,
                )
                .await;
        }
        id
    }

    async fn no_submission_assignment(
        &self,
        module_id: Uuid,
        max_points: &str,
        policy: Option<Value>,
        publish: bool,
    ) -> Uuid {
        let mut body = json!({
            "kind": "assignment",
            "title": "Task",
            "assignment": {
                "type": "no_submission",
                "max_points": max_points,
            },
        });
        if let Some(policy) = policy {
            body["completion_policy"] = policy;
        }
        let id = id_of(
            &self
                .env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/modules/{module_id}/items"),
                    Some(body),
                    201,
                )
                .await,
        );
        if publish {
            self.env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/items/{id}/publish"),
                    None,
                    200,
                )
                .await;
        }
        id
    }

    async fn mark(&self, student: &Account, item_id: Uuid) {
        self.env
            .ok(
                "PUT",
                &student.token,
                &format!("/items/{item_id}/completion"),
                None,
                204,
            )
            .await;
    }

    async fn unmark(&self, student: &Account, item_id: Uuid) {
        self.env
            .ok(
                "DELETE",
                &student.token,
                &format!("/items/{item_id}/completion"),
                None,
                204,
            )
            .await;
    }

    async fn save_grade(&self, assignment_id: Uuid, student_id: Uuid, score: Option<&str>) {
        self.env
            .ok(
                "PUT",
                &self.teacher.token,
                &format!("/assignments/{assignment_id}/grades/{student_id}"),
                Some(json!({"score": score, "feedback": null})),
                200,
            )
            .await;
    }

    async fn publish_grades(&self, assignment_id: Uuid) {
        self.env
            .ok(
                "POST",
                &self.teacher.token,
                &format!("/assignments/{assignment_id}/grades/publish"),
                Some(json!({"students": "all"})),
                200,
            )
            .await;
    }

    async fn my_progress(&self, student: &Account, course_id: Uuid) -> Value {
        self.env
            .ok(
                "GET",
                &student.token,
                &format!("/courses/{course_id}/my-progress"),
                None,
                200,
            )
            .await
    }

    async fn staff_progress(&self, who: &Account, course_id: Uuid, query: &str) -> Value {
        self.env
            .ok(
                "GET",
                &who.token,
                &format!("/courses/{course_id}/progress{query}"),
                None,
                200,
            )
            .await
    }

    async fn drain_outbox(&self) {
        while events::process_once(&self.state.db, &self.state.event_handlers())
            .await
            .expect("process outbox")
            > 0
        {}
    }

    async fn outbox_count(&self, kind: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM events.outbox WHERE type = $1")
            .bind(kind)
            .fetch_one(&self.env.pool)
            .await
            .unwrap()
    }

    async fn course_completed_students(&self, course_id: Uuid) -> Vec<Uuid> {
        let payloads: Vec<Value> = sqlx::query_scalar(
            "SELECT payload FROM events.outbox
             WHERE type = 'course.completed'
             ORDER BY id",
        )
        .fetch_all(&self.env.pool)
        .await
        .unwrap();
        payloads
            .into_iter()
            .filter(|payload| payload["course_id"] == json!(course_id))
            .map(|payload| Uuid::parse_str(payload["student_id"].as_str().unwrap()).unwrap())
            .collect()
    }

    async fn course_completion_row(
        &self,
        course_id: Uuid,
        student_id: Uuid,
    ) -> Option<(Option<DateTime<Utc>>, Option<DateTime<Utc>>)> {
        sqlx::query(
            "SELECT completed_at, completed_announced_at
             FROM progress.course_completions
             WHERE course_id = $1 AND student_id = $2",
        )
        .bind(course_id)
        .bind(student_id)
        .fetch_optional(&self.env.pool)
        .await
        .unwrap()
        .map(|row| (row.get("completed_at"), row.get("completed_announced_at")))
    }
}

#[tokio::test]
async fn course_with_zero_tracked_published_items_never_completes() {
    db_test(async |pool| {
        let w = world(pool).await;

        assert_eq!(
            w.my_progress(&w.student, w.course).await,
            json!({
                "mode": "all_tracked",
                "completed_count": 0,
                "total_count": 0,
                "course_completed": false,
                "completed_at": null,
                "pass_mark": null,
                "current_total": null,
                "pass_mark_met": null,
            })
        );

        // Published item with policy `none`, draft item, future-scheduled item, draft-module item,
        // and a graded draft assignment do not count as visible tracked items.
        w.lecture_with_policy(w.module, Some(json!({"kind": "none"})), true)
            .await;
        w.lecture_with_policy(w.module, Some(json!({"kind": "marked"})), false)
            .await;
        let future_item = w
            .lecture_with_policy(w.module, Some(json!({"kind": "marked"})), true)
            .await;
        w.env
            .ok(
                "PATCH",
                &w.teacher.token,
                &format!("/items/{future_item}"),
                Some(json!({"publish_at": (Utc::now() + Duration::days(1)).to_rfc3339()})),
                200,
            )
            .await;
        let draft_module = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{}/modules", w.course),
                    Some(json!({"title": "Draft Module"})),
                    201,
                )
                .await,
        );
        w.lecture_with_policy(draft_module, Some(json!({"kind": "marked"})), true)
            .await;
        let draft_assignment = w
            .no_submission_assignment(w.module, "10", Some(json!({"kind": "graded"})), false)
            .await;
        w.save_grade(draft_assignment, w.student.id, Some("9"))
            .await;
        w.publish_grades(draft_assignment).await;
        w.drain_outbox().await;

        let my = w.my_progress(&w.student, w.course).await;
        assert_eq!(my["total_count"], 0);
        assert_eq!(my["completed_count"], 0);
        assert_eq!(my["course_completed"], false);
        assert_eq!(my["completed_at"], Value::Null);

        let matrix = w.staff_progress(&w.teacher, w.course, "").await;
        assert_eq!(matrix["items"], json!([]));
        assert_eq!(matrix["students"][0]["total_count"], 0);
        assert_eq!(matrix["students"][0]["completed_count"], 0);
        assert_eq!(matrix["students"][0]["course_completed"], false);

        assert_eq!(w.outbox_count("course.completed").await, 0);
        assert_eq!(w.course_completion_row(w.course, w.student.id).await, None);
    })
    .await;
}

#[tokio::test]
async fn pass_mark_coupling_and_published_grade_completion() {
    // 1. Twelve-point scale refuses `all_tracked_and_pass_mark` with 422 on `mode`.
    db_test(async |pool| {
        let w = world_with(pool, GradingScale::Twelve).await;
        let resp = w
            .env
            .call(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/completion-settings", w.course),
                Some(json!({"mode": "all_tracked_and_pass_mark"})),
            )
            .await;
        let problem = resp.problem(422);
        assert_eq!(problem.errors[0].field, "mode");
        let settings = w
            .env
            .ok(
                "GET",
                &w.teacher.token,
                &format!("/courses/{}/completion-settings", w.course),
                None,
                200,
            )
            .await;
        assert_eq!(settings, json!({"mode": "all_tracked"}));
    })
    .await;

    // 2. Hundred-point scale coupling, 409 on clearing pass_mark, draft vs published grade.
    db_test(async |pool| {
        let w = world(pool).await;
        let exam = w
            .no_submission_assignment(w.module, "100", Some(json!({"kind": "graded"})), true)
            .await;

        // Without pass_mark set -> 422 on `mode`.
        let missing_pm = w
            .env
            .call(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/completion-settings", w.course),
                Some(json!({"mode": "all_tracked_and_pass_mark"})),
            )
            .await;
        assert_eq!(missing_pm.problem(422).errors[0].field, "mode");

        // Set pass_mark = 60, then enable `all_tracked_and_pass_mark`.
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/gradebook/settings", w.course),
                Some(json!({"target": "100", "pass_mark": "60", "layout": "course"})),
                200,
            )
            .await;
        let updated = w
            .env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/completion-settings", w.course),
                Some(json!({"mode": "all_tracked_and_pass_mark"})),
                200,
            )
            .await;
        assert_eq!(updated, json!({"mode": "all_tracked_and_pass_mark"}));

        // Clearing pass_mark while active returns 409 and preserves pass_mark.
        let clear = w
            .env
            .call(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/gradebook/settings", w.course),
                Some(json!({"target": "100", "pass_mark": null, "layout": "course"})),
            )
            .await;
        clear.problem(409);
        let structure = w
            .env
            .ok(
                "GET",
                &w.teacher.token,
                &format!("/courses/{}/gradebook/structure", w.course),
                None,
                200,
            )
            .await;
        assert_eq!(structure["settings"]["pass_mark"], "60.00");

        // Draft grade >= 60 never completes the item or course.
        w.save_grade(exam, w.student.id, Some("80")).await;
        let my_draft = w.my_progress(&w.student, w.course).await;
        assert_eq!(my_draft["completed_count"], 0);
        assert_eq!(my_draft["total_count"], 1);
        assert_eq!(my_draft["course_completed"], false);
        assert_eq!(my_draft["pass_mark"], "60.00");
        assert_eq!(my_draft["current_total"], "0.00");
        assert_eq!(my_draft["pass_mark_met"], false);
        assert_eq!(w.outbox_count("course.completed").await, 0);

        // Published grade < pass_mark completes the item but not the course.
        w.save_grade(exam, w.student.id, Some("50")).await;
        w.publish_grades(exam).await;
        let my_below = w.my_progress(&w.student, w.course).await;
        assert_eq!(my_below["completed_count"], 1);
        assert_eq!(my_below["total_count"], 1);
        assert_eq!(my_below["course_completed"], false);
        assert_eq!(my_below["current_total"], "50.00");
        assert_eq!(my_below["pass_mark_met"], false);
        assert_eq!(w.outbox_count("course.completed").await, 0);

        // Published grade >= pass_mark completes the course and emits `course.completed` once.
        w.save_grade(exam, w.student.id, Some("60")).await;
        w.publish_grades(exam).await;
        let my_pass = w.my_progress(&w.student, w.course).await;
        assert_eq!(my_pass["completed_count"], 1);
        assert_eq!(my_pass["total_count"], 1);
        assert_eq!(my_pass["course_completed"], true);
        assert!(my_pass["completed_at"].is_string());
        assert_eq!(my_pass["pass_mark"], "60.00");
        assert_eq!(my_pass["current_total"], "60.00");
        assert_eq!(my_pass["pass_mark_met"], true);
        assert_eq!(w.outbox_count("course.completed").await, 1);
        assert_eq!(
            w.course_completed_students(w.course).await,
            vec![w.student.id]
        );

        let matrix = w.staff_progress(&w.teacher, w.course, "").await;
        assert_eq!(matrix["mode"], "all_tracked_and_pass_mark");
        assert_eq!(matrix["pass_mark"], "60.00");
        assert_eq!(matrix["students"][0]["course_completed"], true);
        assert_eq!(matrix["students"][0]["current_total"], "60.00");
        assert_eq!(matrix["students"][0]["pass_mark_met"], true);

        // Lowering published grade below pass_mark clears completion; raising it back does not re-emit.
        w.save_grade(exam, w.student.id, Some("40")).await;
        w.publish_grades(exam).await;
        let my_dropped = w.my_progress(&w.student, w.course).await;
        assert_eq!(my_dropped["course_completed"], false);
        assert_eq!(my_dropped["completed_at"], Value::Null);
        assert_eq!(my_dropped["pass_mark_met"], false);

        w.save_grade(exam, w.student.id, Some("75")).await;
        w.publish_grades(exam).await;
        let my_restored = w.my_progress(&w.student, w.course).await;
        assert_eq!(my_restored["course_completed"], true);
        assert_eq!(my_restored["pass_mark_met"], true);
        assert_eq!(w.outbox_count("course.completed").await, 1);
    })
    .await;
}

#[tokio::test]
async fn deleting_last_unfinished_item_rechecks_and_emits_only_for_active_students() {
    db_test(async |pool| {
        let w = world(pool).await;
        let co_teacher = w.env.user("coteacher@x.edu", Role::Teacher).await;
        let assistant = w.env.user("assistant@x.edu", Role::Student).await;
        let dropped = w.env.user("dropped@x.edu", Role::Student).await;
        let disabled = w.env.user("disabled@x.edu", Role::Student).await;

        for (user, role) in [
            (&co_teacher, "teacher"),
            (&assistant, "assistant"),
            (&dropped, "student"),
            (&disabled, "student"),
        ] {
            w.env
                .ok(
                    "PUT",
                    &w.teacher.token,
                    &format!("/courses/{}/members/{}", w.course, user.id),
                    Some(json!({"role": role})),
                    200,
                )
                .await;
        }

        let item1 = w
            .lecture_with_policy(w.module, Some(json!({"kind": "marked"})), true)
            .await;
        let item2 = w
            .lecture_with_policy(w.module, Some(json!({"kind": "marked"})), true)
            .await;

        // Active, dropped, and disabled students all complete item1 while item2 remains unfinished.
        w.mark(&w.student, item1).await;
        w.mark(&dropped, item1).await;
        w.mark(&disabled, item1).await;

        // Remove dropped student and disable disabled student before deleting item2.
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{}/members/{}", w.course, dropped.id),
                None,
                204,
            )
            .await;
        w.env
            .ok(
                "PATCH",
                &w.admin.token,
                &format!("/admin/users/{}", disabled.id),
                Some(json!({"status": "disabled"})),
                200,
            )
            .await;
        w.drain_outbox().await;
        assert_eq!(w.outbox_count("course.completed").await, 0);

        // Teacher deletes the last unfinished item -> emits course.progress_recheck.
        let rechecks_before = w.outbox_count("course.progress_recheck").await;
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/items/{item2}"),
                None,
                204,
            )
            .await;
        assert_eq!(
            w.outbox_count("course.progress_recheck").await,
            rechecks_before + 1
        );
        assert_eq!(w.outbox_count("course.completed").await, 0);

        w.drain_outbox().await;

        // Emitted once, strictly for the active student (not teachers, assistant, dropped, or disabled).
        assert_eq!(w.outbox_count("course.completed").await, 1);
        assert_eq!(
            w.course_completed_students(w.course).await,
            vec![w.student.id]
        );
        assert_eq!(
            w.my_progress(&w.student, w.course).await["course_completed"],
            true
        );
        assert!(
            w.course_completion_row(w.course, w.student.id)
                .await
                .and_then(|(completed, _)| completed)
                .is_some()
        );
        for non_active in [
            w.teacher.id,
            co_teacher.id,
            assistant.id,
            dropped.id,
            disabled.id,
        ] {
            assert!(
                w.course_completion_row(w.course, non_active)
                    .await
                    .and_then(|(completed, _)| completed)
                    .is_none(),
                "non-active member {non_active} must not have completed_at"
            );
        }

        // Re-enrolling `dropped` triggers `enrollment.changed` -> worker completes their course.
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/members/{}", w.course, dropped.id),
                Some(json!({"role": "student"})),
                200,
            )
            .await;
        assert_eq!(w.outbox_count("course.completed").await, 1);
        w.drain_outbox().await;

        assert_eq!(w.outbox_count("course.completed").await, 2);
        assert_eq!(
            w.course_completed_students(w.course).await,
            vec![w.student.id, dropped.id]
        );
        assert_eq!(
            w.my_progress(&dropped, w.course).await["course_completed"],
            true
        );
    })
    .await;
}

#[tokio::test]
async fn gradebook_group_change_triggers_progress_recheck_via_worker() {
    db_test(async |pool| {
        let w = world(pool).await;
        let a1 = w
            .no_submission_assignment(w.module, "50", Some(json!({"kind": "graded"})), true)
            .await;
        let a2 = w
            .no_submission_assignment(w.module, "50", Some(json!({"kind": "graded"})), true)
            .await;

        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/gradebook/settings", w.course),
                Some(json!({"target": "100", "pass_mark": "60", "layout": "custom"})),
                200,
            )
            .await;
        let group = w
            .env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/courses/{}/gradebook/groups", w.course),
                Some(json!({
                    "title": "Exams",
                    "cap": "50",
                    "counts": true,
                    "bonus": false,
                    "assignments": [a1, a2],
                })),
                201,
            )
            .await;
        let group_key = Uuid::parse_str(group["key"].as_str().unwrap()).unwrap();
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/completion-settings", w.course),
                Some(json!({"mode": "all_tracked_and_pass_mark"})),
                200,
            )
            .await;
        w.drain_outbox().await;

        // Publish 50 on each assignment; cap of 50 holds published total below pass_mark (60).
        for a in [a1, a2] {
            w.save_grade(a, w.student.id, Some("50")).await;
            w.publish_grades(a).await;
        }
        let my_capped = w.my_progress(&w.student, w.course).await;
        assert_eq!(my_capped["completed_count"], 2);
        assert_eq!(my_capped["total_count"], 2);
        assert_eq!(my_capped["current_total"], "50.00");
        assert_eq!(my_capped["pass_mark_met"], false);
        assert_eq!(my_capped["course_completed"], false);
        assert_eq!(w.outbox_count("course.completed").await, 0);

        // Lifting the group cap emits `course.progress_recheck`; worker completes the course.
        let rechecks_before = w.outbox_count("course.progress_recheck").await;
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/gradebook/groups/{group_key}", w.course),
                Some(json!({"title": "Exams", "cap": null, "counts": true, "bonus": false})),
                204,
            )
            .await;
        assert_eq!(
            w.outbox_count("course.progress_recheck").await,
            rechecks_before + 1
        );
        assert_eq!(w.outbox_count("course.completed").await, 0);

        w.drain_outbox().await;

        assert_eq!(w.outbox_count("course.completed").await, 1);
        let my_uncapped = w.my_progress(&w.student, w.course).await;
        assert_eq!(my_uncapped["current_total"], "100.00");
        assert_eq!(my_uncapped["pass_mark_met"], true);
        assert_eq!(my_uncapped["course_completed"], true);
    })
    .await;
}

#[tokio::test]
async fn adding_new_tracked_item_clears_completion_and_recompleting_does_not_re_emit() {
    db_test(async |pool| {
        let w = world(pool).await;
        let lec1 = w
            .lecture_with_policy(w.module, Some(json!({"kind": "marked"})), true)
            .await;

        w.mark(&w.student, lec1).await;
        let my_first = w.my_progress(&w.student, w.course).await;
        assert_eq!(my_first["course_completed"], true);
        assert_eq!(my_first["completed_count"], 1);
        assert_eq!(my_first["total_count"], 1);
        assert!(my_first["completed_at"].is_string());
        assert_eq!(w.outbox_count("course.completed").await, 1);
        let (completed_first, announced_first) = w
            .course_completion_row(w.course, w.student.id)
            .await
            .unwrap();
        assert!(completed_first.is_some());
        let announced_first = announced_first.expect("completed_announced_at stamped");

        // Teacher adds and publishes a second tracked item -> recheck clears completed_at only.
        w.lecture_with_policy(w.module, Some(json!({"kind": "marked"})), true)
            .await;
        w.drain_outbox().await;

        let (completed_after_add, announced_after_add) = w
            .course_completion_row(w.course, w.student.id)
            .await
            .unwrap();
        assert!(completed_after_add.is_none());
        assert_eq!(announced_after_add, Some(announced_first));

        let my_incomplete = w.my_progress(&w.student, w.course).await;
        assert_eq!(my_incomplete["course_completed"], false);
        assert_eq!(my_incomplete["completed_count"], 1);
        assert_eq!(my_incomplete["total_count"], 2);
        assert_eq!(my_incomplete["completed_at"], Value::Null);

        // Find the new item and mark it done -> completes again without a second course.completed.
        let matrix = w.staff_progress(&w.teacher, w.course, "").await;
        let lec2 = Uuid::parse_str(matrix["items"][1]["id"].as_str().unwrap()).unwrap();
        w.mark(&w.student, lec2).await;

        let my_recompleted = w.my_progress(&w.student, w.course).await;
        assert_eq!(my_recompleted["course_completed"], true);
        assert_eq!(my_recompleted["completed_count"], 2);
        assert_eq!(my_recompleted["total_count"], 2);
        assert!(my_recompleted["completed_at"].is_string());
        assert_eq!(w.outbox_count("course.completed").await, 1);
    })
    .await;
}

#[tokio::test]
async fn rebuild_facts_restores_wiped_completions_without_events_and_skips_draft_courses() {
    db_test(async |pool| {
        let w = world(pool).await;
        let lec = w
            .lecture_with_policy(w.module, Some(json!({"kind": "marked"})), true)
            .await;
        w.mark(&w.student, lec).await;
        assert_eq!(w.outbox_count("course.completed").await, 1);

        // Draft course with enrolled student, published module, and published graded item never completes.
        let draft_course =
            common::create_course(&w.env.http, &w.teacher.token, "Draft Course").await;
        common::put_member(
            &w.env.http,
            &w.teacher.token,
            draft_course,
            w.student.id,
            "student",
        )
        .await;
        let draft_mod = id_of(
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
        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/modules/{draft_mod}/publish"),
                Some(json!({"cascade": true})),
                200,
            )
            .await;
        let draft_assign = w
            .no_submission_assignment(draft_mod, "10", Some(json!({"kind": "graded"})), true)
            .await;
        w.save_grade(draft_assign, w.student.id, Some("10")).await;
        w.publish_grades(draft_assign).await;
        w.drain_outbox().await;

        assert_eq!(w.outbox_count("course.completed").await, 1);
        assert_eq!(
            w.course_completion_row(draft_course, w.student.id).await,
            None
        );
        assert_eq!(
            w.env
                .call(
                    "GET",
                    &w.student.token,
                    &format!("/courses/{draft_course}/my-progress"),
                    None,
                )
                .await
                .status,
            404
        );
        let draft_matrix = w.staff_progress(&w.teacher, draft_course, "").await;
        assert_eq!(draft_matrix["students"][0]["completed_count"], 1);
        assert_eq!(draft_matrix["students"][0]["total_count"], 1);
        assert_eq!(draft_matrix["students"][0]["course_completed"], false);
        assert_eq!(draft_matrix["students"][0]["completed_at"], Value::Null);
        assert_eq!(
            w.staff_progress(&w.teacher, draft_course, "?status=completed")
                .await["students"],
            json!([])
        );

        // Wipe the published course's completion row, then rebuild.
        sqlx::query("DELETE FROM progress.course_completions WHERE course_id = $1")
            .bind(w.course)
            .execute(&w.env.pool)
            .await
            .unwrap();
        assert_eq!(w.course_completion_row(w.course, w.student.id).await, None);

        let mut tx = w.env.pool.begin().await.unwrap();
        learning::rebuild_facts(&mut tx, w.state.config.institution.grading_scale, None)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let (completed_after, announced_after) = w
            .course_completion_row(w.course, w.student.id)
            .await
            .expect("rebuild_facts restored progress.course_completions row");
        assert!(completed_after.is_some());
        assert_eq!(announced_after, completed_after);
        assert_eq!(
            w.course_completion_row(draft_course, w.student.id).await,
            None
        );
        assert_eq!(w.outbox_count("course.completed").await, 1);
        assert_eq!(
            w.my_progress(&w.student, w.course).await["course_completed"],
            true
        );

        // Subsequent unmark + re-mark emits nothing because completed_announced_at was stamped.
        w.unmark(&w.student, lec).await;
        w.mark(&w.student, lec).await;
        assert_eq!(w.outbox_count("course.completed").await, 1);

        // Archived course remains readable to student (`my-progress` 200) and refuses writes (409).
        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/courses/{}/archive", w.course),
                None,
                200,
            )
            .await;
        assert_eq!(
            w.my_progress(&w.student, w.course).await["course_completed"],
            true
        );
        w.env
            .call(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/completion-settings", w.course),
                Some(json!({"mode": "off"})),
            )
            .await
            .problem(409);
    })
    .await;
}

#[tokio::test]
async fn staff_matrix_filters_and_off_mode_and_openapi_registration() {
    db_test(async |pool| {
        let mut settings = test_settings();
        settings.institution.grading_scale = GradingScale::Hundred;
        let (base, state) = spawn_app(pool.clone(), settings).await;
        let env = Env {
            http: common::Http::new(&base),
            pool,
            base,
        };
        let admin = env.user("admin@x.edu", Role::Admin).await;
        let teacher = env.user("owner@x.edu", Role::Teacher).await;
        let co_teacher = env.user("coteacher@x.edu", Role::Teacher).await;
        let assistant = env.user("assistant@x.edu", Role::Student).await;
        let alice = env.user("alice.alpha@x.edu", Role::Student).await;
        let bob = env.user("bob.beta@x.edu", Role::Student).await;
        let carol = env.user("carol.gamma@x.edu", Role::Student).await;
        let dropped = env.user("dropped.delta@x.edu", Role::Student).await;

        for (user, name, surname) in [
            (&alice, "Alice", "Alpha"),
            (&bob, "Bob", "Beta"),
            (&carol, "Carol", "Gamma"),
            (&dropped, "Dropped", "Delta"),
        ] {
            env.ok(
                "PATCH",
                &admin.token,
                &format!("/admin/users/{}", user.id),
                Some(json!({"name": name, "surname": surname})),
                200,
            )
            .await;
        }

        let (course, module) = env
            .course(&teacher, &[&alice, &bob, &carol, &dropped])
            .await;
        env.ok(
            "PUT",
            &teacher.token,
            &format!("/courses/{course}/members/{}", co_teacher.id),
            Some(json!({"role": "teacher"})),
            200,
        )
        .await;
        env.ok(
            "PUT",
            &teacher.token,
            &format!("/courses/{course}/members/{}", assistant.id),
            Some(json!({"role": "assistant"})),
            200,
        )
        .await;
        env.ok(
            "DELETE",
            &teacher.token,
            &format!("/courses/{course}/members/{}", dropped.id),
            None,
            204,
        )
        .await;

        let w = World {
            env,
            state,
            admin,
            teacher,
            student: alice,
            course,
            module,
        };

        // OpenAPI lists all four progress endpoints and their schemas.
        let doc = w.env.http.get("/openapi.json").send().await.json();
        for (path, method) in [
            ("/api/v1/courses/{id}/completion-settings", "get"),
            ("/api/v1/courses/{id}/completion-settings", "put"),
            ("/api/v1/courses/{id}/my-progress", "get"),
            ("/api/v1/courses/{id}/progress", "get"),
        ] {
            assert!(doc["paths"][path][method].is_object(), "{method} {path}");
        }
        for schema in [
            "CompletionSettingsDto",
            "UpdateCompletionSettingsRequest",
            "MyProgress",
            "CourseProgressMatrix",
        ] {
            assert!(doc["components"]["schemas"][schema].is_object(), "{schema}");
        }

        // Role matrix checks.
        assert_eq!(
            w.env
                .call(
                    "GET",
                    &w.teacher.token,
                    &format!("/courses/{course}/my-progress"),
                    None
                )
                .await
                .status,
            403
        );
        assert_eq!(
            w.env
                .call(
                    "GET",
                    &assistant.token,
                    &format!("/courses/{course}/my-progress"),
                    None
                )
                .await
                .status,
            403
        );
        assert_eq!(
            w.env
                .call(
                    "GET",
                    &w.student.token,
                    &format!("/courses/{course}/progress"),
                    None
                )
                .await
                .status,
            403
        );
        assert_eq!(
            w.env
                .ok(
                    "GET",
                    &w.student.token,
                    &format!("/courses/{course}/completion-settings"),
                    None,
                    200,
                )
                .await,
            json!({"mode": "all_tracked"})
        );
        assert_eq!(
            w.env
                .call(
                    "PUT",
                    &w.student.token,
                    &format!("/courses/{course}/completion-settings"),
                    Some(json!({"mode": "off"})),
                )
                .await
                .status,
            403
        );

        let lec1 = w
            .lecture_with_policy(w.module, Some(json!({"kind": "marked"})), true)
            .await;
        let lec2 = w
            .lecture_with_policy(w.module, Some(json!({"kind": "marked"})), true)
            .await;

        // Alice: 2/2 (completed), Bob: 1/2 (in_progress), Carol: 0/2 (not_started).
        w.mark(&w.student, lec1).await;
        w.mark(&w.student, lec2).await;
        w.mark(&bob, lec1).await;

        // Staff (teacher and assistant) read full matrix sorted by surname, name.
        let full = w.staff_progress(&assistant, course, "").await;
        assert_eq!(full["mode"], "all_tracked");
        assert_eq!(full["pass_mark"], Value::Null);
        assert_eq!(full["items"].as_array().unwrap().len(), 2);
        assert_eq!(full["items"][0]["id"], json!(lec1));
        assert_eq!(full["items"][1]["id"], json!(lec2));

        let rows = full["students"].as_array().unwrap();
        assert_eq!(rows.len(), 3, "only active students appear: {rows:?}");
        assert_eq!(rows[0]["student_id"], json!(w.student.id));
        assert_eq!(rows[0]["completed_count"], 2);
        assert_eq!(rows[0]["total_count"], 2);
        assert_eq!(rows[0]["course_completed"], true);
        assert!(rows[0]["completed_at"].is_string());
        assert_eq!(rows[0]["items"][0]["done"], true);
        assert_eq!(rows[0]["items"][1]["done"], true);

        assert_eq!(rows[1]["student_id"], json!(bob.id));
        assert_eq!(rows[1]["completed_count"], 1);
        assert_eq!(rows[1]["total_count"], 2);
        assert_eq!(rows[1]["course_completed"], false);
        assert_eq!(rows[1]["completed_at"], Value::Null);
        assert_eq!(rows[1]["items"][0]["done"], true);
        assert_eq!(rows[1]["items"][1]["done"], false);

        assert_eq!(rows[2]["student_id"], json!(carol.id));
        assert_eq!(rows[2]["completed_count"], 0);
        assert_eq!(rows[2]["total_count"], 2);
        assert_eq!(rows[2]["course_completed"], false);
        assert_eq!(rows[2]["items"][0]["done"], false);
        assert_eq!(rows[2]["items"][1]["done"], false);

        // `q` filters (name, surname, email, full name, whitespace-only, empty).
        let student_ids = |matrix: Value| -> Vec<Uuid> {
            matrix["students"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| Uuid::parse_str(row["student_id"].as_str().unwrap()).unwrap())
                .collect()
        };
        assert_eq!(
            student_ids(w.staff_progress(&w.teacher, course, "?q=alice").await),
            vec![w.student.id]
        );
        assert_eq!(
            student_ids(w.staff_progress(&w.teacher, course, "?q=BETA").await),
            vec![bob.id]
        );
        assert_eq!(
            student_ids(w.staff_progress(&w.teacher, course, "?q=carol.gamma").await),
            vec![carol.id]
        );
        assert_eq!(
            student_ids(w.staff_progress(&w.teacher, course, "?q=Bob%20Beta").await),
            vec![bob.id]
        );
        assert_eq!(
            student_ids(w.staff_progress(&w.teacher, course, "?q=%20%20%20").await),
            vec![w.student.id, bob.id, carol.id]
        );
        assert_eq!(
            student_ids(w.staff_progress(&w.teacher, course, "?q=").await),
            vec![w.student.id, bob.id, carol.id]
        );

        // `status` filters and combined `q` + `status`.
        assert_eq!(
            student_ids(w.staff_progress(&w.teacher, course, "?status=all").await),
            vec![w.student.id, bob.id, carol.id]
        );
        assert_eq!(
            student_ids(
                w.staff_progress(&w.teacher, course, "?status=completed")
                    .await
            ),
            vec![w.student.id]
        );
        assert_eq!(
            student_ids(
                w.staff_progress(&w.teacher, course, "?status=in_progress")
                    .await
            ),
            vec![bob.id]
        );
        assert_eq!(
            student_ids(
                w.staff_progress(&w.teacher, course, "?status=not_started")
                    .await
            ),
            vec![carol.id]
        );
        assert_eq!(
            student_ids(
                w.staff_progress(&w.teacher, course, "?q=be&status=in_progress")
                    .await
            ),
            vec![bob.id]
        );
        assert!(
            student_ids(
                w.staff_progress(&w.teacher, course, "?q=alice&status=in_progress")
                    .await
            )
            .is_empty()
        );

        // `mode == "off"` hides tracked items and zeros progress counts in both endpoints.
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{course}/completion-settings"),
                Some(json!({"mode": "off"})),
                200,
            )
            .await;
        w.drain_outbox().await;

        assert_eq!(
            w.my_progress(&w.student, course).await,
            json!({
                "mode": "off",
                "completed_count": 0,
                "total_count": 0,
                "course_completed": false,
                "completed_at": null,
                "pass_mark": null,
                "current_total": null,
                "pass_mark_met": null,
            })
        );
        let off_matrix = w.staff_progress(&w.teacher, course, "").await;
        assert_eq!(off_matrix["mode"], "off");
        assert_eq!(off_matrix["pass_mark"], Value::Null);
        assert_eq!(off_matrix["items"], json!([]));
        let off_rows = off_matrix["students"].as_array().unwrap();
        assert_eq!(off_rows.len(), 3);
        for row in off_rows {
            assert_eq!(row["completed_count"], 0);
            assert_eq!(row["total_count"], 0);
            assert_eq!(row["course_completed"], false);
            assert_eq!(row["completed_at"], Value::Null);
            assert_eq!(row["current_total"], Value::Null);
            assert_eq!(row["pass_mark_met"], Value::Null);
            assert_eq!(row["items"], json!([]));
        }
        assert!(
            student_ids(
                w.staff_progress(&w.teacher, course, "?status=completed")
                    .await
            )
            .is_empty()
        );
    })
    .await;
}

#[tokio::test]
async fn restoring_archived_course_emits_progress_recheck_and_evaluates_students() {
    db_test(async |pool| {
        let w = world(pool).await;
        let draft_course =
            common::create_course(&w.env.http, &w.teacher.token, "Archived Restore Course").await;
        common::put_member(
            &w.env.http,
            &w.teacher.token,
            draft_course,
            w.student.id,
            "student",
        )
        .await;
        let m = id_of(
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
        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/modules/{m}/publish"),
                Some(json!({"cascade": true})),
                200,
            )
            .await;
        let assign = w
            .no_submission_assignment(m, "10", Some(json!({"kind": "graded"})), true)
            .await;
        w.save_grade(assign, w.student.id, Some("10")).await;
        w.publish_grades(assign).await;
        w.drain_outbox().await;

        assert_eq!(w.outbox_count("course.completed").await, 0);
        assert_eq!(
            w.course_completion_row(draft_course, w.student.id).await,
            None
        );

        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/courses/{draft_course}/archive"),
                None,
                200,
            )
            .await;
        let rechecks_before = w.outbox_count("course.progress_recheck").await;
        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/courses/{draft_course}/restore"),
                None,
                200,
            )
            .await;
        assert_eq!(
            w.outbox_count("course.progress_recheck").await,
            rechecks_before + 1
        );

        // Restoring an already-published course is a no-op and emits nothing.
        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/courses/{draft_course}/restore"),
                None,
                200,
            )
            .await;
        assert_eq!(
            w.outbox_count("course.progress_recheck").await,
            rechecks_before + 1
        );
        assert_eq!(w.outbox_count("course.completed").await, 0);

        w.drain_outbox().await;

        assert_eq!(w.outbox_count("course.completed").await, 1);
        assert_eq!(
            w.course_completed_students(draft_course).await,
            vec![w.student.id]
        );
        let (completed_at, announced_at) = w
            .course_completion_row(draft_course, w.student.id)
            .await
            .expect("restore recheck completed student");
        assert!(completed_at.is_some());
        assert!(announced_at.is_some());
        assert_eq!(
            w.my_progress(&w.student, draft_course).await["course_completed"],
            true
        );
    })
    .await;
}
