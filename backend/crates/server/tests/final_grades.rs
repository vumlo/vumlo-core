//! End-to-end HTTP integration tests and migration backfill verification for final grades
//! (ADR-0100).

mod common;

use ::access::test_support::Role;
use common::{Account, Env, bare_db_test, db_test, id_of, spawn_app, test_settings};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use vumlo_config::{GradingScale, InstitutionMode};

struct World {
    env: Env,
    admin: Account,
    teacher: Account,
    assistant: Account,
    alice: Account,
    bob: Account,
    carol: Account,
    stranger: Account,
}

async fn world_with(pool: PgPool, mode: InstitutionMode, scale: GradingScale) -> World {
    let mut settings = test_settings();
    settings.institution.mode = mode;
    settings.institution.grading_scale = scale;
    let (base, _state) = spawn_app(pool.clone(), settings).await;
    let env = Env {
        http: common::Http::new(&base),
        pool,
        base,
    };
    let admin = env.user("admin@x.edu", Role::Admin).await;
    let teacher = env.user("teacher@x.edu", Role::Teacher).await;
    let assistant = env.user("assistant@x.edu", Role::Student).await;
    let alice = env.user("alice@x.edu", Role::Student).await;
    let bob = env.user("bob@x.edu", Role::Student).await;
    let carol = env.user("carol@x.edu", Role::Student).await;
    let stranger = env.user("stranger@x.edu", Role::Student).await;

    for (user, name, surname) in [
        (&alice, "Alice", "Alpha"),
        (&bob, "Bob", "Beta"),
        (&carol, "Carol", "Gamma"),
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

    World {
        env,
        admin,
        teacher,
        assistant,
        alice,
        bob,
        carol,
        stranger,
    }
}

impl World {
    async fn create_course_with(
        &self,
        title: &str,
        term_id: Option<Uuid>,
        students: &[&Account],
        publish: bool,
    ) -> Uuid {
        let mut body = json!({ "title": title });
        if let Some(term_id) = term_id {
            body["term_id"] = json!(term_id);
        }
        let course = id_of(
            &self
                .env
                .ok("POST", &self.teacher.token, "/courses", Some(body), 201)
                .await,
        );
        for student in students {
            self.env
                .ok(
                    "PUT",
                    &self.teacher.token,
                    &format!("/courses/{course}/members/{}", student.id),
                    Some(json!({"role": "student"})),
                    200,
                )
                .await;
        }
        if publish {
            self.env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/courses/{course}/publish"),
                    None,
                    200,
                )
                .await;
        }
        course
    }

    async fn create_module(
        &self,
        course: Uuid,
        title: &str,
        parent_id: Option<Uuid>,
        publish: bool,
    ) -> Uuid {
        let mut body = json!({ "title": title });
        if let Some(parent_id) = parent_id {
            body["parent_id"] = json!(parent_id);
        }
        let module = id_of(
            &self
                .env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/courses/{course}/modules"),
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
                    &format!("/modules/{module}/publish"),
                    Some(json!({"cascade": false})),
                    200,
                )
                .await;
        }
        module
    }

    async fn create_assignment(&self, module: Uuid, title: &str, max_points: &str) -> Uuid {
        let item = id_of(
            &self
                .env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/modules/{module}/items"),
                    Some(json!({
                        "kind": "assignment",
                        "title": title,
                        "assignment": {
                            "type": "no_submission",
                            "max_points": max_points,
                        }
                    })),
                    201,
                )
                .await,
        );
        self.env
            .ok(
                "POST",
                &self.teacher.token,
                &format!("/items/{item}/publish"),
                None,
                200,
            )
            .await;
        item
    }

    async fn save_assignment_grade(&self, assignment: Uuid, student: Uuid, score: &str) {
        self.env
            .ok(
                "PUT",
                &self.teacher.token,
                &format!("/assignments/{assignment}/grades/{student}"),
                Some(json!({"score": score, "feedback": null})),
                200,
            )
            .await;
    }

    async fn publish_assignment_grade(&self, assignment: Uuid, student: Uuid) {
        self.env
            .ok(
                "POST",
                &self.teacher.token,
                &format!("/assignments/{assignment}/grades/publish"),
                Some(json!({"students": [student]})),
                200,
            )
            .await;
    }

    async fn save_final_draft(
        &self,
        who: &Account,
        course: Uuid,
        period: Uuid,
        student: Uuid,
        body: Value,
    ) -> Value {
        self.env
            .ok(
                "PUT",
                &who.token,
                &format!("/courses/{course}/final-grades/periods/{period}/students/{student}"),
                Some(body),
                200,
            )
            .await
    }

    async fn publish_final(&self, who: &Account, course: Uuid, period: Uuid, body: Value) -> Value {
        self.env
            .ok(
                "POST",
                &who.token,
                &format!("/courses/{course}/final-grades/periods/{period}/publish"),
                Some(body),
                200,
            )
            .await
    }

    async fn board(&self, who: &Account, course: Uuid) -> Value {
        self.env
            .ok(
                "GET",
                &who.token,
                &format!("/courses/{course}/final-grades"),
                None,
                200,
            )
            .await
    }

    async fn outbox_events(&self, kind: &str) -> Vec<Value> {
        sqlx::query_scalar!(
            "SELECT payload FROM events.outbox WHERE type = $1 ORDER BY occurred_at, id",
            kind
        )
        .fetch_all(&self.env.pool)
        .await
        .unwrap()
    }
}

fn row_for(board: &Value, student: Uuid) -> &Value {
    board["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["user_id"] == json!(student))
        .expect("student row on board")
}

fn cell_for(row: &Value, period: Uuid) -> &Value {
    row["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cell| cell["period_id"] == json!(period))
        .expect("period cell on row")
}

fn final_grade_mutations(
    course: Uuid,
    period: Uuid,
    student: Uuid,
) -> Vec<(&'static str, String, Option<Value>)> {
    vec![
        (
            "POST",
            format!("/courses/{course}/final-grades/periods"),
            Some(json!({"title": "Extra", "source": "whole_course"})),
        ),
        (
            "POST",
            format!("/courses/{course}/final-grades/periods/preset"),
            Some(json!({"preset": "single_final"})),
        ),
        (
            "PATCH",
            format!("/courses/{course}/final-grades/periods/{period}"),
            Some(json!({"title": "Renamed"})),
        ),
        (
            "DELETE",
            format!("/courses/{course}/final-grades/periods/{period}"),
            None,
        ),
        (
            "PUT",
            format!("/courses/{course}/final-grades/periods/order"),
            Some(json!({"period_ids": [period]})),
        ),
        (
            "PUT",
            format!("/courses/{course}/final-grades/periods/{period}/students/{student}"),
            Some(json!({"score": "90", "status": null, "comment": null})),
        ),
        (
            "POST",
            format!("/courses/{course}/final-grades/periods/{period}/apply-suggested"),
            Some(json!({"overwrite": false})),
        ),
        (
            "POST",
            format!("/courses/{course}/final-grades/periods/{period}/publish"),
            Some(json!({})),
        ),
    ]
}

#[tokio::test]
async fn school_year_preset_modules_suggestions_apply_publish_rollup_outbox_and_retraction() {
    db_test(async |pool| {
        let w = world_with(pool, InstitutionMode::School, GradingScale::Twelve).await;

        // OpenAPI lists all 13 final-grades endpoints and DTO schemas.
        let spec = w.env.http.get("/openapi.json").send().await.json();
        for (path, method) in [
            ("/api/v1/courses/{id}/final-grades/periods", "get"),
            ("/api/v1/courses/{id}/final-grades/periods", "post"),
            ("/api/v1/courses/{id}/final-grades/periods/preset", "post"),
            (
                "/api/v1/courses/{id}/final-grades/periods/{period_id}",
                "patch",
            ),
            (
                "/api/v1/courses/{id}/final-grades/periods/{period_id}",
                "delete",
            ),
            ("/api/v1/courses/{id}/final-grades/periods/order", "put"),
            ("/api/v1/courses/{id}/final-grades", "get"),
            (
                "/api/v1/courses/{id}/final-grades/periods/{period_id}/students/{student_id}",
                "put",
            ),
            (
                "/api/v1/courses/{id}/final-grades/periods/{period_id}/apply-suggested",
                "post",
            ),
            (
                "/api/v1/courses/{id}/final-grades/periods/{period_id}/publish",
                "post",
            ),
            (
                "/api/v1/courses/{id}/final-grades/periods/{period_id}/students/{student_id}/history",
                "get",
            ),
            ("/api/v1/courses/{id}/my-final-grades", "get"),
            ("/api/v1/me/final-grades", "get"),
        ] {
            assert!(
                spec["paths"][path][method].is_object(),
                "missing OpenAPI operation {method} {path}"
            );
        }
        for schema in [
            "GradingPeriodDto",
            "CreatePeriodRequest",
            "ApplyPeriodPresetRequest",
            "UpdatePeriodRequest",
            "ReorderPeriodsRequest",
            "FinalGradeBoardResponse",
            "SaveFinalGradeRequest",
            "ApplySuggestedRequest",
            "ApplySuggestedResponse",
            "PublishFinalGradesRequest",
            "FinalGradeHistoryEntryDto",
            "MyCourseFinalGradesResponse",
            "MyFinalGradesResponse",
        ] {
            assert!(
                spec["components"]["schemas"][schema].is_object(),
                "missing OpenAPI schema {schema}"
            );
        }

        let course = w
            .create_course_with("Algebra 10-A", None, &[&w.alice, &w.bob, &w.carol], true)
            .await;

        // School course starts with 0 periods.
        assert_eq!(
            w.env
                .ok(
                    "GET",
                    &w.teacher.token,
                    &format!("/courses/{course}/final-grades/periods"),
                    None,
                    200,
                )
                .await,
            json!([])
        );

        // Apply `school_year` preset -> Semester 1, Semester 2, Year.
        let periods = w
            .env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{course}/final-grades/periods/preset"),
                    Some(json!({"preset": "school_year"})),
                    201,
                )
                .await;
        let list = periods.as_array().unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0]["title"], "Semester 1");
        assert_eq!(list[0]["source"], "modules");
        assert_eq!(list[0]["module_ids"], json!([]));
        assert_eq!(list[1]["title"], "Semester 2");
        assert_eq!(list[1]["source"], "modules");
        assert_eq!(list[2]["title"], "Year");
        assert_eq!(list[2]["source"], "periods");
        let sem1 = id_of(&list[0]);
        let sem2 = id_of(&list[1]);
        let year = id_of(&list[2]);
        assert_eq!(list[2]["source_period_ids"], json!([sem1, sem2]));

        // Second preset fails with 409.
        w.env
            .call(
                "POST",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/preset"),
                Some(json!({"preset": "single_final"})),
            )
            .await
            .problem(409);

        // Modules (including a submodule under m1) and assignments.
        let m1 = w.create_module(course, "Module 1", None, true).await;
        let sub1 = w.create_module(course, "Sub 1", Some(m1), true).await;
        let m2 = w.create_module(course, "Module 2", None, true).await;

        // Submodule is rejected when scoping a `modules` period (422).
        w.env
            .call(
                "PATCH",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{sem1}"),
                Some(json!({"module_ids": [sub1]})),
            )
            .await
            .problem(422);

        // Referenced child period cannot become a `periods` rollup (409) or be deleted (409).
        w.env
            .call(
                "PATCH",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{sem1}"),
                Some(json!({"source": "periods", "source_period_ids": [sem2]})),
            )
            .await
            .problem(409);
        w.env
            .call(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{sem1}"),
                None,
            )
            .await
            .problem(409);

        // Scope Semester 1 -> [m1], Semester 2 -> [m2].
        let updated_sem1 = w
            .env
            .ok(
                "PATCH",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{sem1}"),
                Some(json!({"module_ids": [m1]})),
                200,
            )
            .await;
        assert_eq!(updated_sem1["module_ids"], json!([m1]));
        w.env
            .ok(
                "PATCH",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{sem2}"),
                Some(json!({"module_ids": [m2]})),
                200,
            )
            .await;

        // Reorder rejects incomplete list (422) and accepts full list (200).
        w.env
            .call(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/order"),
                Some(json!({"period_ids": [sem1, sem2]})),
            )
            .await
            .problem(422);
        let reordered = w
            .env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/order"),
                Some(json!({"period_ids": [sem2, sem1, year]})),
                200,
            )
            .await;
        assert_eq!(id_of(&reordered[0]), sem2);
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/order"),
                Some(json!({"period_ids": [sem1, sem2, year]})),
                200,
            )
            .await;

        let a1 = w.create_assignment(m1, "Test 1", "12").await;
        let a2 = w.create_assignment(sub1, "Lab 1", "12").await;
        let a3 = w.create_assignment(m2, "Test 2", "12").await;

        // Alice: a1=9 published, a2=10 published + 12 unpublished draft (must NOT alter suggestion).
        // Alice: a3=11 draft-only -> Semester 2 has no published marks yet, unpublished_drafts=1.
        w.save_assignment_grade(a1, w.alice.id, "9").await;
        w.publish_assignment_grade(a1, w.alice.id).await;
        w.save_assignment_grade(a2, w.alice.id, "10").await;
        w.publish_assignment_grade(a2, w.alice.id).await;
        w.save_assignment_grade(a2, w.alice.id, "12").await;
        w.save_assignment_grade(a3, w.alice.id, "11").await;

        // Bob: a1=8 published, plus manual final draft 11 with comment on Semester 1.
        w.save_assignment_grade(a1, w.bob.id, "8").await;
        w.publish_assignment_grade(a1, w.bob.id).await;
        w.save_final_draft(
            &w.teacher,
            course,
            sem1,
            w.bob.id,
            json!({"score": "11", "status": null, "comment": "Keep comment"}),
        )
        .await;

        let b1 = w.board(&w.teacher, course).await;
        assert_eq!(b1["grading_scale"], "twelve");
        assert_eq!(b1["target"], Value::Null);
        assert_eq!(b1["pass_mark"], Value::Null);

        let alice_row = row_for(&b1, w.alice.id);
        let alice_s1 = cell_for(alice_row, sem1);
        assert_eq!(alice_s1["suggested_score"], "10");
        assert_eq!(alice_s1["raw_suggested"], "9.50");
        assert_eq!(alice_s1["unpublished_drafts"], 1);
        assert_eq!(alice_s1["missing_sources"], 0);
        let alice_s2 = cell_for(alice_row, sem2);
        assert_eq!(alice_s2["suggested_score"], Value::Null);
        assert_eq!(alice_s2["raw_suggested"], Value::Null);
        assert_eq!(alice_s2["unpublished_drafts"], 1);
        let alice_yr = cell_for(alice_row, year);
        assert_eq!(alice_yr["suggested_score"], Value::Null);
        assert_eq!(alice_yr["missing_sources"], 2);

        let bob_s1 = cell_for(row_for(&b1, w.bob.id), sem1);
        assert_eq!(bob_s1["draft_score"], "11");
        assert_eq!(bob_s1["draft_comment"], "Keep comment");
        assert_eq!(bob_s1["has_unpublished_changes"], true);
        assert_eq!(bob_s1["suggested_score"], "8");

        // Apply suggested (overwrite=false): fills Alice (10), skips Bob (draft 11) and Carol (None).
        let applied_no_overwrite = w
            .env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{sem1}/apply-suggested"),
                Some(json!({"overwrite": false})),
                200,
            )
            .await;
        assert_eq!(
            applied_no_overwrite,
            json!({"applied_count": 1, "skipped_count": 2})
        );

        // Apply suggested (overwrite=true): updates Bob to 8 while preserving "Keep comment".
        let applied_overwrite = w
            .env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{sem1}/apply-suggested"),
                Some(json!({"overwrite": true})),
                200,
            )
            .await;
        assert_eq!(
            applied_overwrite,
            json!({"applied_count": 2, "skipped_count": 1})
        );

        // Before publishing Semester 1, Year rollup reports unpublished_drafts = 1 for Alice & Bob.
        let b_pre_pub = w.board(&w.teacher, course).await;
        assert_eq!(
            cell_for(row_for(&b_pre_pub, w.alice.id), year)["unpublished_drafts"],
            1
        );
        assert_eq!(
            cell_for(row_for(&b_pre_pub, w.bob.id), year)["unpublished_drafts"],
            1
        );

        // Publish Semester 1 -> emits `final_grade.published` for Alice and Bob (IDs only).
        let pub_s1 = w
            .publish_final(&w.teacher, course, sem1, json!({}))
            .await;
        let pub_s1_ids: Vec<Uuid> = serde_json::from_value(pub_s1["published"].clone()).unwrap();
        assert_eq!(pub_s1_ids.len(), 2);
        assert!(pub_s1_ids.contains(&w.alice.id));
        assert!(pub_s1_ids.contains(&w.bob.id));

        let outbox_after_s1 = w.outbox_events("final_grade.published").await;
        assert_eq!(outbox_after_s1.len(), 2);
        for payload in &outbox_after_s1 {
            assert_eq!(payload["course_id"], json!(course));
            assert_eq!(payload["period_id"], json!(sem1));
            assert!(payload["student_id"].is_string());
            assert!(payload.get("score").is_none());
            assert!(payload.get("status").is_none());
            assert!(payload.get("comment").is_none());
        }

        // Publish Alice's a3 (11), apply Semester 2 for Alice, save Exempt for Bob, publish Semester 2.
        w.publish_assignment_grade(a3, w.alice.id).await;
        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{sem2}/apply-suggested"),
                Some(json!({"student_ids": [w.alice.id], "overwrite": false})),
                200,
            )
            .await;
        w.save_final_draft(
            &w.teacher,
            course,
            sem2,
            w.bob.id,
            json!({"score": null, "status": "exempt", "comment": null}),
        )
        .await;
        w.publish_final(&w.teacher, course, sem2, json!({})).await;
        assert_eq!(w.outbox_events("final_grade.published").await.len(), 4);

        // Board now suggests Year = 11 (10.50) for Alice, and Year = 8 (Exempt skipped) for Bob.
        let b2 = w.board(&w.teacher, course).await;
        let alice_yr2 = cell_for(row_for(&b2, w.alice.id), year);
        assert_eq!(alice_yr2["suggested_score"], "11");
        assert_eq!(alice_yr2["raw_suggested"], "10.50");
        assert_eq!(alice_yr2["missing_sources"], 0);
        let bob_yr2 = cell_for(row_for(&b2, w.bob.id), year);
        assert_eq!(bob_yr2["suggested_score"], "8");
        assert_eq!(bob_yr2["raw_suggested"], "8.00");
        assert_eq!(bob_yr2["missing_sources"], 0);

        // Bob's student endpoint reflects published Semester 1 score and Semester 2 status (`exempt`).
        let bob_mine = w
            .env
            .ok(
                "GET",
                &w.bob.token,
                &format!("/courses/{course}/my-final-grades"),
                None,
                200,
            )
            .await;
        assert_eq!(bob_mine["periods"].as_array().unwrap().len(), 2);
        assert_eq!(bob_mine["periods"][0]["score"], "8");
        assert_eq!(bob_mine["periods"][1]["score"], Value::Null);
        assert_eq!(bob_mine["periods"][1]["status"], "exempt");

        // Apply and publish Year for Alice -> emits 1 event (total 5).
        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{year}/apply-suggested"),
                Some(json!({"student_ids": [w.alice.id], "overwrite": false})),
                200,
            )
            .await;
        w.publish_final(
            &w.teacher,
            course,
            year,
            json!({"student_ids": [w.alice.id]}),
        )
        .await;
        let outbox_after_yr = w.outbox_events("final_grade.published").await;
        assert_eq!(outbox_after_yr.len(), 5);
        assert_eq!(outbox_after_yr[4]["period_id"], json!(year));
        assert_eq!(outbox_after_yr[4]["student_id"], json!(w.alice.id));

        // History for Bob in Semester 1 is newest first: publish -> apply_suggested -> save_draft.
        let bob_history = w
            .env
            .ok(
                "GET",
                &w.teacher.token,
                &format!(
                    "/courses/{course}/final-grades/periods/{sem1}/students/{}/history",
                    w.bob.id
                ),
                None,
                200,
            )
            .await;
        let entries = bob_history["items"].as_array().unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0]["action"], "publish");
        assert_eq!(entries[0]["score"], "8");
        assert_eq!(entries[0]["comment"], "Keep comment");
        assert_eq!(entries[1]["action"], "apply_suggested");
        assert_eq!(entries[1]["score"], "8");
        assert_eq!(entries[1]["comment"], "Keep comment");
        assert_eq!(entries[2]["action"], "save_draft");
        assert_eq!(entries[2]["score"], "11");
        assert_eq!(entries[2]["comment"], "Keep comment");

        // Retract Alice's Semester 1 final grade -> publishes retraction, records history, emits NO event!
        let cleared = w
            .save_final_draft(
                &w.teacher,
                course,
                sem1,
                w.alice.id,
                json!({"score": null, "status": null, "comment": null}),
            )
            .await;
        assert_eq!(cleared["draft_score"], Value::Null);
        assert_eq!(cleared["has_unpublished_changes"], true);

        let retracted = w
            .publish_final(
                &w.teacher,
                course,
                sem1,
                json!({"student_ids": [w.alice.id]}),
            )
            .await;
        assert_eq!(retracted["published"], json!([w.alice.id]));
        assert_eq!(
            w.outbox_events("final_grade.published").await.len(),
            5,
            "retraction must not emit final_grade.published"
        );

        let alice_mine = w
            .env
            .ok(
                "GET",
                &w.alice.token,
                &format!("/courses/{course}/my-final-grades"),
                None,
                200,
            )
            .await;
        let mine_period_ids: Vec<Uuid> = alice_mine["periods"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| Uuid::parse_str(p["period_id"].as_str().unwrap()).unwrap())
            .collect();
        assert_eq!(mine_period_ids, vec![sem2, year]);
    })
    .await;
}

#[tokio::test]
async fn assistant_permissions_hundred_validation_archived_course_and_delete_guards() {
    db_test(async |pool| {
        let w = world_with(pool, InstitutionMode::University, GradingScale::Hundred).await;
        let course = w
            .create_course_with("Algorithms", None, &[&w.alice], true)
            .await;
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{course}/members/{}", w.assistant.id),
                Some(json!({"role": "assistant"})),
                200,
            )
            .await;

        // `can.manage_final_grades` reflects role.
        assert_eq!(
            w.env
                .ok(
                    "GET",
                    &w.teacher.token,
                    &format!("/courses/{course}"),
                    None,
                    200
                )
                .await["can"]["manage_final_grades"],
            true
        );
        assert_eq!(
            w.env
                .ok(
                    "GET",
                    &w.assistant.token,
                    &format!("/courses/{course}"),
                    None,
                    200
                )
                .await["can"]["manage_final_grades"],
            false
        );
        assert_eq!(
            w.env
                .ok(
                    "GET",
                    &w.alice.token,
                    &format!("/courses/{course}"),
                    None,
                    200
                )
                .await["can"]["manage_final_grades"],
            false
        );

        let periods = w
            .env
            .ok(
                "GET",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods"),
                None,
                200,
            )
            .await;
        assert_eq!(periods.as_array().unwrap().len(), 1);
        assert_eq!(periods[0]["title"], "Final");
        assert_eq!(periods[0]["source"], "whole_course");
        assert_eq!(periods[0]["position"], 0);
        let period = id_of(&periods[0]);

        // Assistant reads periods, board, and history (200), but gets 403 on every mutation.
        w.env
            .ok(
                "GET",
                &w.assistant.token,
                &format!("/courses/{course}/final-grades/periods"),
                None,
                200,
            )
            .await;
        w.board(&w.assistant, course).await;
        w.env
            .ok(
                "GET",
                &w.assistant.token,
                &format!(
                    "/courses/{course}/final-grades/periods/{period}/students/{}/history",
                    w.alice.id
                ),
                None,
                200,
            )
            .await;

        for (method, path, body) in final_grade_mutations(course, period, w.alice.id) {
            w.env
                .call(method, &w.assistant.token, &path, body)
                .await
                .problem(403);
        }

        // Hundred-scale custom target/pass_mark, suggestion `passed`, manual 2dp entry & validation.
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{course}/gradebook/settings"),
                Some(json!({"target": "120", "pass_mark": "72", "layout": "course"})),
                200,
            )
            .await;
        let m = w.create_module(course, "Exams", None, true).await;
        let exam = w.create_assignment(m, "Exam", "120").await;
        w.save_assignment_grade(exam, w.alice.id, "71.40").await;
        w.publish_assignment_grade(exam, w.alice.id).await;

        let board = w.board(&w.teacher, course).await;
        assert_eq!(board["grading_scale"], "hundred");
        assert_eq!(board["target"], "120.00");
        assert_eq!(board["pass_mark"], "72.00");
        let cell = cell_for(row_for(&board, w.alice.id), period);
        assert_eq!(cell["suggested_score"], "71");
        assert_eq!(cell["raw_suggested"], "71.40");
        assert_eq!(cell["passed"], false);

        for (bad_body, expected_field) in [
            (
                json!({"score": "120.01", "status": null, "comment": null}),
                "score",
            ),
            (
                json!({"score": "-0.01", "status": null, "comment": null}),
                "score",
            ),
            (
                json!({"score": "10.123", "status": null, "comment": null}),
                "score",
            ),
            (
                json!({"score": "80", "status": "passed", "comment": null}),
                "status",
            ),
            (
                json!({"score": null, "status": null, "comment": "Comment only"}),
                "comment",
            ),
        ] {
            let err = w
                .env
                .call(
                    "PUT",
                    &w.teacher.token,
                    &format!(
                        "/courses/{course}/final-grades/periods/{period}/students/{}",
                        w.alice.id
                    ),
                    Some(bad_body),
                )
                .await
                .problem(422);
            assert_eq!(err.errors[0].field, expected_field);
        }

        // Manual 2dp score accepted; admin publishes -> writes audit log!
        let saved = w
            .save_final_draft(
                &w.teacher,
                course,
                period,
                w.alice.id,
                json!({"score": "115.75", "status": null, "comment": "Honors"}),
            )
            .await;
        assert_eq!(saved["draft_score"], "115.75");
        let app_admin = w.env.app_user("app-admin-fg@x.edu", Role::Admin).await;
        w.publish_final(&app_admin, course, period, json!({})).await;
        let audited = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM events.audit_log
               WHERE resource_id = $1 AND actor_id = $2 AND action = 'final_grades.publish'"#,
            course,
            app_admin.id
        )
        .fetch_one(&w.env.pool)
        .await
        .unwrap();
        assert_eq!(audited, 1);

        // Period with grades cannot be deleted (409); empty extra period can (204).
        w.env
            .call(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{period}"),
                None,
            )
            .await
            .problem(409);
        let extra = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{course}/final-grades/periods"),
                    Some(json!({"title": "Extra", "source": "whole_course"})),
                    201,
                )
                .await,
        );
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{extra}"),
                None,
                204,
            )
            .await;

        // Archiving the course keeps reads 200 and freezes every write with 409.
        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/courses/{course}/archive"),
                None,
                200,
            )
            .await;
        w.board(&w.teacher, course).await;
        w.env
            .ok(
                "GET",
                &w.alice.token,
                &format!("/courses/{course}/my-final-grades"),
                None,
                200,
            )
            .await;
        w.env
            .ok("GET", &w.alice.token, "/me/final-grades", None, 200)
            .await;

        for (method, path, body) in final_grade_mutations(course, period, w.alice.id) {
            w.env
                .call(method, &w.teacher.token, &path, body)
                .await
                .problem(409);
        }
    })
    .await;
}

#[tokio::test]
async fn student_and_former_student_visibility_never_exposes_drafts() {
    db_test(async |pool| {
        let w = world_with(pool, InstitutionMode::School, GradingScale::Twelve).await;

        let term = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.admin.token,
                    "/terms",
                    Some(json!({
                        "name": "Fall 2026",
                        "starts_on": "2026-09-01",
                        "ends_on": "2026-12-31",
                    })),
                    201,
                )
                .await,
        );
        let open_course = w
            .create_course_with("Physics", Some(term), &[&w.alice, &w.bob], true)
            .await;
        w.env
            .ok(
                "PATCH",
                &w.teacher.token,
                &format!("/courses/{open_course}/info"),
                Some(json!({"code": "PHYS-101"})),
                200,
            )
            .await;
        let draft_course = w
            .create_course_with("Hidden Draft Course", None, &[&w.alice], false)
            .await;

        let p_open = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{open_course}/final-grades/periods"),
                    Some(json!({"title": "Final", "source": "whole_course"})),
                    201,
                )
                .await,
        );
        let p_draft = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{draft_course}/final-grades/periods"),
                    Some(json!({"title": "Final", "source": "whole_course"})),
                    201,
                )
                .await,
        );

        // Published grade on draft course remains hidden from students.
        w.save_final_draft(
            &w.teacher,
            draft_course,
            p_draft,
            w.alice.id,
            json!({"score": "11", "status": null, "comment": "Draft course grade"}),
        )
        .await;
        w.publish_final(&w.teacher, draft_course, p_draft, json!({}))
            .await;

        // Draft-only grade on open course for Alice must stay hidden.
        w.save_final_draft(
            &w.teacher,
            open_course,
            p_open,
            w.alice.id,
            json!({"score": "7", "status": null, "comment": "Secret draft"}),
        )
        .await;

        let alice_before_pub = w
            .env
            .http
            .get(&format!("/courses/{open_course}/my-final-grades"))
            .bearer(&w.alice.token)
            .send()
            .await;
        assert_eq!(alice_before_pub.status, 200);
        let body_text = String::from_utf8(alice_before_pub.body.clone()).unwrap();
        assert!(!body_text.contains("draft_"), "{body_text}");
        assert!(!body_text.contains("Secret draft"), "{body_text}");
        assert_eq!(alice_before_pub.json()["periods"], json!([]));

        assert_eq!(
            w.env
                .ok("GET", &w.alice.token, "/me/final-grades", None, 200)
                .await,
            json!({"courses": []})
        );
        w.env
            .call(
                "GET",
                &w.alice.token,
                &format!("/courses/{draft_course}/my-final-grades"),
                None,
            )
            .await
            .problem(404);

        // Publish 9 for Bob, overwrite draft with 12 (unpublished), then remove Bob from roster.
        w.save_final_draft(
            &w.teacher,
            open_course,
            p_open,
            w.bob.id,
            json!({"score": "9", "status": null, "comment": "Published Bob"}),
        )
        .await;
        w.publish_final(
            &w.teacher,
            open_course,
            p_open,
            json!({"student_ids": [w.bob.id]}),
        )
        .await;
        w.save_final_draft(
            &w.teacher,
            open_course,
            p_open,
            w.bob.id,
            json!({"score": "12", "status": null, "comment": "Unpublished Bob"}),
        )
        .await;
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{open_course}/members/{}", w.bob.id),
                None,
                204,
            )
            .await;

        // Publish 10 for Alice, then save unpublished draft 12 (must never appear to Alice).
        w.save_final_draft(
            &w.teacher,
            open_course,
            p_open,
            w.alice.id,
            json!({"score": "10", "status": null, "comment": "Published Alice"}),
        )
        .await;
        w.publish_final(
            &w.teacher,
            open_course,
            p_open,
            json!({"student_ids": [w.alice.id]}),
        )
        .await;
        w.save_final_draft(
            &w.teacher,
            open_course,
            p_open,
            w.alice.id,
            json!({"score": "12", "status": null, "comment": "Hidden Alice edit"}),
        )
        .await;

        // Active student Alice sees published 10 only.
        let alice_course_resp = w
            .env
            .http
            .get(&format!("/courses/{open_course}/my-final-grades"))
            .bearer(&w.alice.token)
            .send()
            .await;
        assert_eq!(alice_course_resp.status, 200);
        let alice_course_text = String::from_utf8(alice_course_resp.body.clone()).unwrap();
        assert!(!alice_course_text.contains("draft_"));
        assert!(!alice_course_text.contains("Hidden Alice edit"));
        let alice_course_json = alice_course_resp.json();
        assert_eq!(alice_course_json["periods"].as_array().unwrap().len(), 1);
        assert_eq!(alice_course_json["periods"][0]["score"], "10");
        assert_eq!(
            alice_course_json["periods"][0]["comment"],
            "Published Alice"
        );

        let alice_me = w
            .env
            .ok("GET", &w.alice.token, "/me/final-grades", None, 200)
            .await;
        assert_eq!(alice_me["courses"].as_array().unwrap().len(), 1);
        assert_eq!(alice_me["courses"][0]["former"], false);
        assert_eq!(alice_me["courses"][0]["course_code"], "PHYS-101");
        assert_eq!(alice_me["courses"][0]["term_name"], "Fall 2026");
        assert_eq!(alice_me["courses"][0]["periods"][0]["score"], "10");

        // Staff board shows Bob as `former: true`; writes to former student return 409 / 422.
        let board = w.board(&w.teacher, open_course).await;
        assert_eq!(row_for(&board, w.bob.id)["former"], true);
        assert_eq!(row_for(&board, w.alice.id)["former"], false);
        w.env
            .call(
                "PUT",
                &w.teacher.token,
                &format!(
                    "/courses/{open_course}/final-grades/periods/{p_open}/students/{}",
                    w.bob.id
                ),
                Some(json!({"score": "11", "status": null, "comment": null})),
            )
            .await
            .problem(409);
        w.env
            .call(
                "POST",
                &w.teacher.token,
                &format!("/courses/{open_course}/final-grades/periods/{p_open}/publish"),
                Some(json!({"student_ids": [w.bob.id]})),
            )
            .await
            .problem(422);

        // Former student Bob retains visibility to published 9 only, never draft 12.
        let bob_course_resp = w
            .env
            .http
            .get(&format!("/courses/{open_course}/my-final-grades"))
            .bearer(&w.bob.token)
            .send()
            .await;
        assert_eq!(bob_course_resp.status, 200);
        let bob_course_text = String::from_utf8(bob_course_resp.body.clone()).unwrap();
        assert!(!bob_course_text.contains("draft_"));
        assert!(!bob_course_text.contains("Unpublished Bob"));
        let bob_course_json = bob_course_resp.json();
        assert_eq!(bob_course_json["periods"].as_array().unwrap().len(), 1);
        assert_eq!(bob_course_json["periods"][0]["score"], "9");
        assert_eq!(bob_course_json["periods"][0]["comment"], "Published Bob");

        let bob_me = w
            .env
            .ok("GET", &w.bob.token, "/me/final-grades", None, 200)
            .await;
        assert_eq!(bob_me["courses"].as_array().unwrap().len(), 1);
        assert_eq!(bob_me["courses"][0]["former"], true);
        assert_eq!(bob_me["courses"][0]["course_code"], "PHYS-101");
        assert_eq!(bob_me["courses"][0]["term_name"], "Fall 2026");
        assert_eq!(bob_me["courses"][0]["periods"][0]["score"], "9");

        // Role boundaries on student endpoints.
        w.env
            .call(
                "GET",
                &w.teacher.token,
                &format!("/courses/{open_course}/my-final-grades"),
                None,
            )
            .await
            .problem(403);
        w.env
            .call(
                "GET",
                &w.stranger.token,
                &format!("/courses/{open_course}/my-final-grades"),
                None,
            )
            .await
            .problem(404);
        assert_eq!(
            w.env
                .ok("GET", &w.teacher.token, "/me/final-grades", None, 200)
                .await,
            json!({"courses": []})
        );
        w.env.http.get("/me/final-grades").send().await.problem(401);
    })
    .await;
}

#[tokio::test]
async fn twelve_scale_rejects_zero_and_fractional_scores_with_422() {
    db_test(async |pool| {
        let w = world_with(pool, InstitutionMode::School, GradingScale::Twelve).await;
        let course = w
            .create_course_with("Literature", None, &[&w.alice], true)
            .await;
        let period = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{course}/final-grades/periods"),
                    Some(json!({"title": "Final", "source": "whole_course"})),
                    201,
                )
                .await,
        );

        for bad_score in [
            json!("0"),
            json!("9.5"),
            json!("13"),
            json!("-1"),
            json!(10),
        ] {
            let err = w
                .env
                .call(
                    "PUT",
                    &w.teacher.token,
                    &format!(
                        "/courses/{course}/final-grades/periods/{period}/students/{}",
                        w.alice.id
                    ),
                    Some(json!({"score": bad_score, "status": null, "comment": null})),
                )
                .await
                .problem(422);
            assert_eq!(err.errors[0].field, "score", "bad score: {bad_score}");
        }

        let valid = w
            .save_final_draft(
                &w.teacher,
                course,
                period,
                w.alice.id,
                json!({"score": "10", "status": null, "comment": null}),
            )
            .await;
        assert_eq!(valid["draft_score"], "10");

        let status = w
            .save_final_draft(
                &w.teacher,
                course,
                period,
                w.alice.id,
                json!({"score": null, "status": "not_attested", "comment": null}),
            )
            .await;
        assert_eq!(status["draft_status"], "not_attested");
    })
    .await;
}

async fn seed_pre_0061_courses(pool: &PgPool, mode: &str) -> (Uuid, Uuid) {
    let owner_id = Uuid::now_v7();
    let regular_id = Uuid::now_v7();
    let template_id = Uuid::now_v7();

    // A runtime query: the schema this test writes is the one before 0066, which the macros no
    // longer check against.
    sqlx::query(
        "INSERT INTO auth.users (id, email, name, surname, role)
         VALUES ($1, 'backfill-owner@x.edu', 'Backfill', 'Owner', 'teacher')",
    )
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();

    sqlx::query!(
        "INSERT INTO teaching.courses (id, kind, title, owner_id, created_by)
         VALUES ($1, 'regular', 'Regular Pre-0061', $3, $3),
                ($2, 'template', 'Template Pre-0061', $3, $3)",
        regular_id,
        template_id,
        owner_id
    )
    .execute(pool)
    .await
    .unwrap();

    sqlx::query!("INSERT INTO org.installation (mode) VALUES ($1)", mode)
        .execute(pool)
        .await
        .unwrap();

    (regular_id, template_id)
}

#[tokio::test]
async fn migration_0061_backfills_final_period_only_for_regular_courses_in_university_mode() {
    bare_db_test(async |pool| {
        db::MIGRATOR.run_to(60, &pool).await.unwrap();
        let (regular_id, template_id) = seed_pre_0061_courses(&pool, "university").await;

        db::MIGRATOR.run(&pool).await.unwrap();

        let regular_periods = sqlx::query!(
            "SELECT title, position, source FROM final_grades.periods WHERE course_id = $1",
            regular_id
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(regular_periods.len(), 1);
        assert_eq!(regular_periods[0].title, "Final");
        assert_eq!(regular_periods[0].position, 0);
        assert_eq!(regular_periods[0].source, "whole_course");

        let template_count = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM final_grades.periods WHERE course_id = $1"#,
            template_id
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(template_count, 0);
    })
    .await;

    bare_db_test(async |pool| {
        db::MIGRATOR.run_to(60, &pool).await.unwrap();
        let (regular_id, template_id) = seed_pre_0061_courses(&pool, "school").await;

        db::MIGRATOR.run(&pool).await.unwrap();

        let count = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM final_grades.periods WHERE course_id IN ($1, $2)"#,
            regular_id,
            template_id
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 0);
    })
    .await;
}

fn parse_xlsx_rows(xlsx_bytes: &[u8]) -> Vec<Vec<String>> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let script = r#"
import io, json, re, sys, zipfile
import xml.etree.ElementTree as ET

def col_idx(ref):
    m = re.match(r"([A-Z]+)", ref)
    n = 0
    for ch in m.group(1):
        n = n * 26 + (ord(ch) - ord("A") + 1)
    return n - 1

data = sys.stdin.buffer.read()
with zipfile.ZipFile(io.BytesIO(data)) as z:
    shared = []
    if "xl/sharedStrings.xml" in z.namelist():
        sst = ET.fromstring(z.read("xl/sharedStrings.xml"))
        for si in sst:
            shared.append("".join(t.text or "" for t in si.iter() if t.tag.endswith("}t") or t.tag == "t"))
    sheet = ET.fromstring(z.read("xl/worksheets/sheet1.xml"))
    rows = []
    for row in sheet.iter():
        if not (row.tag.endswith("}row") or row.tag == "row"):
            continue
        cells = {}
        for c in row:
            if not (c.tag.endswith("}c") or c.tag == "c"):
                continue
            if any(x.tag.endswith("}f") or x.tag == "f" for x in c):
                raise ValueError(f"unexpected formula element in cell {c.attrib.get('r')}")
            idx = col_idx(c.attrib["r"])
            t = c.attrib.get("t", "")
            val = ""
            if t == "s":
                v = next((x for x in c if x.tag.endswith("}v") or x.tag == "v"), None)
                if v is not None and v.text is not None:
                    val = shared[int(v.text)]
            elif t == "inlineStr":
                val = "".join(x.text or "" for x in c.iter() if x.tag.endswith("}t") or x.tag == "t")
            else:
                v = next((x for x in c if x.tag.endswith("}v") or x.tag == "v"), None)
                if v is not None and v.text is not None:
                    val = v.text
            cells[idx] = val
        max_c = max(cells.keys(), default=-1)
        rows.append([cells.get(i, "") for i in range(max_c + 1)])
    print(json.dumps(rows))
"#;

    let mut child = Command::new("python3")
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn python3 to parse xlsx");
    child
        .stdin
        .as_mut()
        .expect("python3 stdin")
        .write_all(xlsx_bytes)
        .expect("write xlsx bytes to python3");
    let out = child.wait_with_output().expect("wait for python3");
    assert!(
        out.status.success(),
        "python3 xlsx parser failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("parsed xlsx json rows")
}

#[tokio::test]
async fn university_and_school_course_lifecycle_periods_and_delete_guards() {
    db_test(async |pool| {
        let w = world_with(pool, InstitutionMode::University, GradingScale::Hundred).await;
        let uni_course = w
            .create_course_with("Linear Algebra", None, &[&w.alice], false)
            .await;

        let periods = w
            .env
            .ok(
                "GET",
                &w.teacher.token,
                &format!("/courses/{uni_course}/final-grades/periods"),
                None,
                200,
            )
            .await;
        assert_eq!(periods.as_array().unwrap().len(), 1);
        assert_eq!(periods[0]["title"], "Final");
        assert_eq!(periods[0]["source"], "whole_course");
        assert_eq!(periods[0]["position"], 0);
        let final_id = id_of(&periods[0]);

        // Preset fails with 409 because University mode already created "Final".
        w.env
            .call(
                "POST",
                &w.teacher.token,
                &format!("/courses/{uni_course}/final-grades/periods/preset"),
                Some(json!({"preset": "single_final"})),
            )
            .await
            .problem(409);

        // Deleting "Final" leaves 0 periods; subsequent GETs never recreate it.
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{uni_course}/final-grades/periods/{final_id}"),
                None,
                204,
            )
            .await;
        assert_eq!(
            w.env
                .ok(
                    "GET",
                    &w.teacher.token,
                    &format!("/courses/{uni_course}/final-grades/periods"),
                    None,
                    200,
                )
                .await,
            json!([])
        );
        assert_eq!(w.board(&w.teacher, uni_course).await["periods"], json!([]));

        // A course with an empty period (auto-created "Final") can be deleted.
        let deletable_uni = w
            .create_course_with("Empty Uni Course", None, &[&w.alice], false)
            .await;
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{deletable_uni}"),
                None,
                204,
            )
            .await;
        w.env
            .call(
                "GET",
                &w.teacher.token,
                &format!("/courses/{deletable_uni}"),
                None,
            )
            .await
            .problem(404);

        // Draft or published final grades block DELETE /courses/{id} with 409.
        let guarded_course = w
            .create_course_with("Guarded Uni Course", None, &[&w.alice], false)
            .await;
        let guarded_periods = w
            .env
            .ok(
                "GET",
                &w.teacher.token,
                &format!("/courses/{guarded_course}/final-grades/periods"),
                None,
                200,
            )
            .await;
        let guarded_period = id_of(&guarded_periods[0]);
        w.save_final_draft(
            &w.teacher,
            guarded_course,
            guarded_period,
            w.alice.id,
            json!({"score": "88", "status": null, "comment": null}),
        )
        .await;
        w.env
            .call(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{guarded_course}"),
                None,
            )
            .await
            .problem(409);

        w.publish_final(&w.teacher, guarded_course, guarded_period, json!({}))
            .await;
        w.env
            .call(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{guarded_course}"),
                None,
            )
            .await
            .problem(409);
    })
    .await;

    db_test(async |pool| {
        let w = world_with(pool, InstitutionMode::School, GradingScale::Twelve).await;
        let school_course = w
            .create_course_with("Biology 10", None, &[&w.alice], false)
            .await;
        assert_eq!(
            w.env
                .ok(
                    "GET",
                    &w.teacher.token,
                    &format!("/courses/{school_course}/final-grades/periods"),
                    None,
                    200,
                )
                .await,
            json!([])
        );
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{school_course}"),
                None,
                204,
            )
            .await;
    })
    .await;
}

#[tokio::test]
async fn template_round_trip_preserves_periods_across_school_and_university_modes() {
    // 1. School mode: Modules + Periods rollup structure preserved with remapped IDs.
    db_test(async |pool| {
        let w = world_with(pool, InstitutionMode::School, GradingScale::Twelve).await;
        let course = w
            .create_course_with("World History", None, &[&w.alice], false)
            .await;
        let m1 = w.create_module(course, "Module 1", None, false).await;
        let m2 = w.create_module(course, "Module 2", None, false).await;

        let p1 = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{course}/final-grades/periods"),
                    Some(json!({
                        "title": "Term 1",
                        "source": "modules",
                        "module_ids": [m1],
                    })),
                    201,
                )
                .await,
        );
        let p2 = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{course}/final-grades/periods"),
                    Some(json!({
                        "title": "Term 2",
                        "source": "modules",
                        "module_ids": [m2],
                    })),
                    201,
                )
                .await,
        );
        let p3 = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{course}/final-grades/periods"),
                    Some(json!({
                        "title": "Annual",
                        "source": "periods",
                        "source_period_ids": [p1, p2],
                    })),
                    201,
                )
                .await,
        );

        let tpl_id = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{course}/template"),
                    Some(json!({})),
                    201,
                )
                .await,
        );
        let tpl_content = w
            .env
            .ok(
                "GET",
                &w.teacher.token,
                &format!("/courses/{tpl_id}/content"),
                None,
                200,
            )
            .await;
        let tpl_modules = tpl_content["modules"].as_array().unwrap();
        let tpl_m1 = id_of(
            tpl_modules
                .iter()
                .find(|m| m["title"] == "Module 1")
                .unwrap(),
        );
        let tpl_m2 = id_of(
            tpl_modules
                .iter()
                .find(|m| m["title"] == "Module 2")
                .unwrap(),
        );
        assert_ne!(tpl_m1, m1);
        assert_ne!(tpl_m2, m2);

        let tpl_periods = w
            .env
            .ok(
                "GET",
                &w.teacher.token,
                &format!("/courses/{tpl_id}/final-grades/periods"),
                None,
                200,
            )
            .await;
        let tpl_periods = tpl_periods.as_array().unwrap();
        assert_eq!(tpl_periods.len(), 3);
        let tpl_p1 = id_of(&tpl_periods[0]);
        let tpl_p2 = id_of(&tpl_periods[1]);
        let tpl_p3 = id_of(&tpl_periods[2]);
        assert_ne!(tpl_p1, p1);
        assert_ne!(tpl_p2, p2);
        assert_ne!(tpl_p3, p3);
        assert_eq!(tpl_periods[0]["module_ids"], json!([tpl_m1]));
        assert_eq!(tpl_periods[1]["module_ids"], json!([tpl_m2]));
        let mut tpl_sources: Vec<String> = tpl_periods[2]["source_period_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        tpl_sources.sort();
        let mut expected_tpl_sources = vec![tpl_p1.to_string(), tpl_p2.to_string()];
        expected_tpl_sources.sort();
        assert_eq!(tpl_sources, expected_tpl_sources);

        let copy_id = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/templates/{tpl_id}/courses"),
                    Some(json!({})),
                    201,
                )
                .await,
        );
        let copy_content = w
            .env
            .ok(
                "GET",
                &w.teacher.token,
                &format!("/courses/{copy_id}/content"),
                None,
                200,
            )
            .await;
        let copy_modules = copy_content["modules"].as_array().unwrap();
        let copy_m1 = id_of(
            copy_modules
                .iter()
                .find(|m| m["title"] == "Module 1")
                .unwrap(),
        );
        let copy_m2 = id_of(
            copy_modules
                .iter()
                .find(|m| m["title"] == "Module 2")
                .unwrap(),
        );
        assert_ne!(copy_m1, tpl_m1);
        assert_ne!(copy_m2, tpl_m2);

        let copy_periods = w
            .env
            .ok(
                "GET",
                &w.teacher.token,
                &format!("/courses/{copy_id}/final-grades/periods"),
                None,
                200,
            )
            .await;
        let copy_periods = copy_periods.as_array().unwrap();
        assert_eq!(copy_periods.len(), 3);
        let copy_p1 = id_of(&copy_periods[0]);
        let copy_p2 = id_of(&copy_periods[1]);
        let copy_p3 = id_of(&copy_periods[2]);
        assert_ne!(copy_p1, tpl_p1);
        assert_ne!(copy_p2, tpl_p2);
        assert_ne!(copy_p3, tpl_p3);
        assert_eq!(copy_periods[0]["title"], "Term 1");
        assert_eq!(copy_periods[0]["source"], "modules");
        assert_eq!(copy_periods[0]["module_ids"], json!([copy_m1]));
        assert_eq!(copy_periods[1]["title"], "Term 2");
        assert_eq!(copy_periods[1]["source"], "modules");
        assert_eq!(copy_periods[1]["module_ids"], json!([copy_m2]));
        assert_eq!(copy_periods[2]["title"], "Annual");
        assert_eq!(copy_periods[2]["source"], "periods");
        let mut copy_sources: Vec<String> = copy_periods[2]["source_period_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        copy_sources.sort();
        let mut expected_copy_sources = vec![copy_p1.to_string(), copy_p2.to_string()];
        expected_copy_sources.sort();
        assert_eq!(copy_sources, expected_copy_sources);
    })
    .await;

    // 2. University mode: non-empty template preserves copied periods without adding "Final";
    //    0-period template initializes "Final".
    db_test(async |pool| {
        let w = world_with(pool, InstitutionMode::University, GradingScale::Hundred).await;

        // Non-empty template (custom Modules + Periods rollup, no "Final").
        let custom_course = w
            .create_course_with("Systems Design", None, &[], false)
            .await;
        let auto_final = id_of(
            &w.env
                .ok(
                    "GET",
                    &w.teacher.token,
                    &format!("/courses/{custom_course}/final-grades/periods"),
                    None,
                    200,
                )
                .await[0],
        );
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{custom_course}/final-grades/periods/{auto_final}"),
                None,
                204,
            )
            .await;

        let m1 = w.create_module(custom_course, "Part A", None, false).await;
        let m2 = w.create_module(custom_course, "Part B", None, false).await;
        let p_mid = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{custom_course}/final-grades/periods"),
                    Some(json!({
                        "title": "Midterm",
                        "source": "modules",
                        "module_ids": [m1],
                    })),
                    201,
                )
                .await,
        );
        let p_proj = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{custom_course}/final-grades/periods"),
                    Some(json!({
                        "title": "Project",
                        "source": "modules",
                        "module_ids": [m2],
                    })),
                    201,
                )
                .await,
        );
        let _p_comp = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{custom_course}/final-grades/periods"),
                    Some(json!({
                        "title": "Composite",
                        "source": "periods",
                        "source_period_ids": [p_mid, p_proj],
                    })),
                    201,
                )
                .await,
        );

        let non_empty_tpl = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{custom_course}/template"),
                    Some(json!({})),
                    201,
                )
                .await,
        );
        let from_non_empty = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/templates/{non_empty_tpl}/courses"),
                    Some(json!({})),
                    201,
                )
                .await,
        );
        let copied_periods = w
            .env
            .ok(
                "GET",
                &w.teacher.token,
                &format!("/courses/{from_non_empty}/final-grades/periods"),
                None,
                200,
            )
            .await;
        let titles: Vec<&str> = copied_periods
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["title"].as_str().unwrap())
            .collect();
        assert_eq!(titles, vec!["Midterm", "Project", "Composite"]);

        // 0-period University template initializes "Final" when instantiated.
        let empty_course = w
            .create_course_with("Empty Periods Source", None, &[], false)
            .await;
        let empty_auto_final = id_of(
            &w.env
                .ok(
                    "GET",
                    &w.teacher.token,
                    &format!("/courses/{empty_course}/final-grades/periods"),
                    None,
                    200,
                )
                .await[0],
        );
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{empty_course}/final-grades/periods/{empty_auto_final}"),
                None,
                204,
            )
            .await;

        let empty_tpl = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{empty_course}/template"),
                    Some(json!({})),
                    201,
                )
                .await,
        );
        assert_eq!(
            w.env
                .ok(
                    "GET",
                    &w.teacher.token,
                    &format!("/courses/{empty_tpl}/final-grades/periods"),
                    None,
                    200,
                )
                .await,
            json!([])
        );
        let from_empty = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/templates/{empty_tpl}/courses"),
                    Some(json!({})),
                    201,
                )
                .await,
        );
        let init_periods = w
            .env
            .ok(
                "GET",
                &w.teacher.token,
                &format!("/courses/{from_empty}/final-grades/periods"),
                None,
                200,
            )
            .await;
        assert_eq!(init_periods.as_array().unwrap().len(), 1);
        assert_eq!(init_periods[0]["title"], "Final");
        assert_eq!(init_periods[0]["source"], "whole_course");
        assert_eq!(init_periods[0]["position"], 0);
    })
    .await;
}

#[tokio::test]
async fn xlsx_export_includes_published_final_grades_and_never_leaks_drafts() {
    db_test(async |pool| {
        let w = world_with(pool, InstitutionMode::School, GradingScale::Hundred).await;
        let course = w
            .create_course_with("Applied Math", None, &[&w.alice, &w.bob, &w.carol], true)
            .await;
        let module = w.create_module(course, "Week 1", None, true).await;
        let hw = w.create_assignment(module, "Homework", "100").await;
        w.save_assignment_grade(hw, w.alice.id, "88").await;
        w.publish_assignment_grade(hw, w.alice.id).await;
        // Draft-only assignment mark for Bob must also never appear.
        w.save_assignment_grade(hw, w.bob.id, "77").await;

        let p_final = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{course}/final-grades/periods"),
                    Some(json!({"title": "Final", "source": "whole_course"})),
                    201,
                )
                .await,
        );
        let p_sem1 = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{course}/final-grades/periods"),
                    Some(json!({"title": "Semester 1", "source": "whole_course"})),
                    201,
                )
                .await,
        );
        let p_sem2 = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{course}/final-grades/periods"),
                    Some(json!({"title": "Semester 2", "source": "whole_course"})),
                    201,
                )
                .await,
        );

        let _p_formula = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{course}/final-grades/periods"),
                    Some(json!({"title": "=SUM(A1)", "source": "whole_course"})),
                    201,
                )
                .await,
        );

        // Alice: published 92.50 in Final (overwritten with draft 41.25), draft-only 63.75 in Sem 1,
        // published "exempt" in Sem 2.
        w.save_final_draft(
            &w.teacher,
            course,
            p_final,
            w.alice.id,
            json!({"score": "92.50", "status": null, "comment": null}),
        )
        .await;
        w.publish_final(
            &w.teacher,
            course,
            p_final,
            json!({"student_ids": [w.alice.id]}),
        )
        .await;
        w.save_final_draft(
            &w.teacher,
            course,
            p_final,
            w.alice.id,
            json!({"score": "41.25", "status": null, "comment": null}),
        )
        .await;
        w.save_final_draft(
            &w.teacher,
            course,
            p_sem1,
            w.alice.id,
            json!({"score": "63.75", "status": null, "comment": null}),
        )
        .await;
        w.save_final_draft(
            &w.teacher,
            course,
            p_sem2,
            w.alice.id,
            json!({"score": null, "status": "exempt", "comment": null}),
        )
        .await;
        w.publish_final(
            &w.teacher,
            course,
            p_sem2,
            json!({"student_ids": [w.alice.id]}),
        )
        .await;

        // Bob: published "not_attested" in Final (overwritten with draft "failed"), published 85 in Sem 1,
        // draft-only "passed" in Sem 2.
        w.save_final_draft(
            &w.teacher,
            course,
            p_final,
            w.bob.id,
            json!({"score": null, "status": "not_attested", "comment": null}),
        )
        .await;
        w.publish_final(
            &w.teacher,
            course,
            p_final,
            json!({"student_ids": [w.bob.id]}),
        )
        .await;
        w.save_final_draft(
            &w.teacher,
            course,
            p_final,
            w.bob.id,
            json!({"score": null, "status": "failed", "comment": null}),
        )
        .await;
        w.save_final_draft(
            &w.teacher,
            course,
            p_sem1,
            w.bob.id,
            json!({"score": "85", "status": null, "comment": null}),
        )
        .await;
        w.publish_final(
            &w.teacher,
            course,
            p_sem1,
            json!({"student_ids": [w.bob.id]}),
        )
        .await;
        w.save_final_draft(
            &w.teacher,
            course,
            p_sem2,
            w.bob.id,
            json!({"score": null, "status": "passed", "comment": null}),
        )
        .await;

        // Remove Carol from roster after publishing one assignment grade so her Note cell is
        // "left the course" right after the final-grade columns.
        w.save_assignment_grade(hw, w.carol.id, "50").await;
        w.publish_assignment_grade(hw, w.carol.id).await;
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{course}/members/{}", w.carol.id),
                None,
                204,
            )
            .await;

        let resp = w
            .env
            .http
            .get(&format!("/courses/{course}/gradebook/export.xlsx"))
            .bearer(&w.teacher.token)
            .send()
            .await;
        assert_eq!(resp.status, 200);
        assert_eq!(&resp.body[..2], b"PK");
        assert_eq!(
            resp.header("content-type"),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        );
        assert!(
            resp.header("content-disposition")
                .starts_with("attachment;")
        );
        assert_eq!(resp.header("cache-control"), "private, no-store");

        let rows = parse_xlsx_rows(&resp.body);
        assert_eq!(rows.len(), 4, "header + 3 students: {rows:?}");
        let header = &rows[0];
        let tail = &header[header.len() - 5..];
        assert_eq!(
            tail,
            &[
                "Final",
                "Final: Semester 1",
                "Final: Semester 2",
                "Final: =SUM(A1)",
                "Note",
            ]
        );

        let final_col = header.len() - 5;
        let sem1_col = header.len() - 4;
        let sem2_col = header.len() - 3;
        let formula_col = header.len() - 2;
        let note_col = header.len() - 1;

        let alice_row = rows
            .iter()
            .skip(1)
            .find(|r| r[0] == "Alpha" && r[1] == "Alice")
            .expect("Alice row");
        assert_eq!(alice_row[final_col].parse::<f64>().unwrap(), 92.5);
        assert_eq!(alice_row[sem1_col], "");
        assert_eq!(alice_row[sem2_col], "Exempt");
        assert_eq!(
            alice_row.get(formula_col).map(String::as_str).unwrap_or(""),
            ""
        );
        assert_eq!(
            alice_row.get(note_col).map(String::as_str).unwrap_or(""),
            ""
        );

        let bob_row = rows
            .iter()
            .skip(1)
            .find(|r| r[0] == "Beta" && r[1] == "Bob")
            .expect("Bob row");
        assert_eq!(bob_row[final_col], "Not attested");
        assert_eq!(bob_row[sem1_col].parse::<f64>().unwrap(), 85.0);
        assert_eq!(bob_row.get(sem2_col).map(String::as_str).unwrap_or(""), "");
        assert_eq!(
            bob_row.get(formula_col).map(String::as_str).unwrap_or(""),
            ""
        );
        assert_eq!(bob_row.get(note_col).map(String::as_str).unwrap_or(""), "");

        let carol_row = rows
            .iter()
            .skip(1)
            .find(|r| r[0] == "Gamma" && r[1] == "Carol")
            .expect("Carol row");
        assert_eq!(carol_row[final_col], "");
        assert_eq!(carol_row[sem1_col], "");
        assert_eq!(carol_row[sem2_col], "");
        assert_eq!(carol_row[formula_col], "");
        assert_eq!(carol_row[note_col], "left the course");

        // Confirm no unpublished draft score or status appears anywhere in any data row.
        for row in rows.iter().skip(1) {
            for cell in row {
                assert_ne!(cell, "41.25", "draft final score leaked: {rows:?}");
                assert_ne!(cell, "63.75", "draft final score leaked: {rows:?}");
                assert_ne!(cell, "77", "draft assignment score leaked: {rows:?}");
                assert_ne!(cell, "Failed", "draft final status leaked: {rows:?}");
                assert_ne!(cell, "Passed", "draft final status leaked: {rows:?}");
            }
        }
    })
    .await;
}
