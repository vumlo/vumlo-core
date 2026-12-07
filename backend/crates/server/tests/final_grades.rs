//! End-to-end HTTP integration tests and migration backfill verification for final grades
//! (ADR-0100).

mod common;

use ::common::Role;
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
                "POST",
                &w.teacher.token,
                &format!("/courses/{course}/final-grades/periods/preset"),
                Some(json!({"preset": "single_final"})),
                201,
            )
            .await;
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

    sqlx::query!(
        "INSERT INTO auth.users (id, email, name, surname, role)
         VALUES ($1, 'backfill-owner@x.edu', 'Backfill', 'Owner', 'teacher')",
        owner_id
    )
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
