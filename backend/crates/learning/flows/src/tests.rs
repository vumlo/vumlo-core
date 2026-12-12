use access::Actor;
use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{LearningError, items, submissions};
use activity::EffectiveProfiles;
use assessment::{AssessmentError, Attempt, Draft, DueDraft};
use content::{Assignment, ContentTitle, Item, ItemRules, NewItemInput};

/// `db_test` for the unit tests of this crate: what they emit needs the registry of subscribers
/// installed, as the server does at start (ADR-0093), and what they read the activity types
/// (ADR-0097).
pub(crate) async fn db_test(body: impl AsyncFnOnce(PgPool)) {
    events::testing::ensure_installed(crate::subscribers);
    install_types();
    test_support::db_test(body).await;
}

fn install_types() {
    activity::ensure_installed(|| activity::types::builtin_types().unwrap());
}

/// The built-in type `id`, from the installed registry.
pub(crate) fn kind(id: &str) -> activity::GradedKind {
    install_types();
    activity::get_graded(id).unwrap()
}

/// The error of `assessment` in the error of a flow; any other error is a fault of the test.
fn assessment_error(error: LearningError) -> AssessmentError {
    match error {
        LearningError::Assessment(error) => error,
        other => panic!("a flow failed outside assessment: {other:?}"),
    }
}

/// Saves a draft the way the route does: the files it names are checked in the flow.
pub(crate) async fn save_draft(
    conn: &mut PgConnection,
    actor: &Actor,
    assignment_id: Uuid,
    content: &serde_json::Value,
    profiles: &EffectiveProfiles,
    now: DateTime<Utc>,
) -> Result<Draft, AssessmentError> {
    submissions::save_draft(conn, actor, assignment_id, content, profiles, now)
        .await
        .map_err(assessment_error)
}

/// Submits the draft the way the route does.
pub(crate) async fn submit(
    conn: &mut PgConnection,
    actor: &Actor,
    assignment_id: Uuid,
    profiles: &EffectiveProfiles,
    now: DateTime<Utc>,
) -> Result<Attempt, AssessmentError> {
    submissions::submit(conn, actor, assignment_id, profiles, now)
        .await
        .map_err(assessment_error)
}

/// Submits a due draft the way the scheduler does.
pub(crate) async fn auto_submit(
    conn: &mut PgConnection,
    due: &DueDraft,
    profiles: &EffectiveProfiles,
    now: DateTime<Utc>,
) -> Result<Attempt, AssessmentError> {
    submissions::auto_submit(conn, due, profiles, now)
        .await
        .map_err(assessment_error)
}

/// Creates a `text` item, or an assignment when `assignment` is given, the way the route does: the
/// files it names are checked in the flow.
pub(crate) async fn create_item(
    conn: &mut PgConnection,
    actor: &Actor,
    rules: ItemRules<'_>,
    module_id: Uuid,
    title: ContentTitle,
    body: Option<serde_json::Value>,
    assignment: Option<Assignment>,
) -> Result<Item, LearningError> {
    let input = match assignment {
        Some(assignment) => NewItemInput::assignment(title, body, assignment),
        None => NewItemInput::resource(
            title,
            activity::get(activity::types::lecture::ID).unwrap(),
            body,
        ),
    };
    items::create_item(conn, actor, rules, module_id, input).await
}

async fn user_actor_with_role(
    pool: &PgPool,
    email: &str,
    role: access::test_support::Role,
) -> Actor {
    let hash = auth::hash_password("irrelevant").await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let user = auth::create_user_unaudited_for_tests(
        &mut tx,
        auth::NewUser {
            email: auth::Email::parse(email).unwrap(),
            name: auth::PersonName::name("Test").unwrap(),
            surname: auth::PersonName::surname("User").unwrap(),
            kind: role.kind(),
            roles: auth::roles_for_tests(role),
        },
        hash,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Actor::for_tests(user.id, role, Uuid::now_v7())
}

#[tokio::test]
async fn courses_create_initializes_default_period_only_in_university_mode() {
    use crate::courses;
    use final_grades::{PeriodSource, delete_period, list_periods};
    use teaching::CourseTitle;
    use vumlo_config::InstitutionMode;

    db_test(async |pool| {
        let owner = user_actor_with_role(
            &pool,
            "owner-create@x.edu",
            access::test_support::Role::Teacher,
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let uni_course = courses::create(
            &mut tx,
            &owner,
            InstitutionMode::University,
            CourseTitle::parse("Uni Algorithms").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let school_course = courses::create(
            &mut tx,
            &owner,
            InstitutionMode::School,
            CourseTitle::parse("School Algebra").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();

        let uni_periods = list_periods(&mut tx, &owner, uni_course.id).await.unwrap();
        assert_eq!(uni_periods.len(), 1);
        assert_eq!(uni_periods[0].title, "Final");
        assert_eq!(uni_periods[0].position, 0);
        assert_eq!(uni_periods[0].source, PeriodSource::WholeCourse);
        assert!(uni_periods[0].module_ids.is_empty());
        assert!(uni_periods[0].source_period_ids.is_empty());

        let school_periods = list_periods(&mut tx, &owner, school_course.id)
            .await
            .unwrap();
        assert!(school_periods.is_empty());

        // Deleting the auto-created "Final" period leaves 0 periods (it does not reappear on read).
        delete_period(&mut tx, &owner, uni_course.id, uni_periods[0].id)
            .await
            .unwrap();
        assert!(
            list_periods(&mut tx, &owner, uni_course.id)
                .await
                .unwrap()
                .is_empty()
        );

        tx.commit().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn courses_delete_guards_final_grades_and_purges_empty_periods() {
    use crate::courses;
    use access::CourseRole;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use common::ApiError;
    use final_grades::{
        FinalGradeInput, PeriodPreset, apply_preset, publish_final_grades, save_draft,
    };
    use teaching::{self, CourseTitle};
    use vumlo_config::{GradingScale, InstitutionMode};

    db_test(async |pool| {
        let owner = user_actor_with_role(
            &pool,
            "owner-del-fg@x.edu",
            access::test_support::Role::Teacher,
        )
        .await;
        let student = user_actor_with_role(
            &pool,
            "student-del-fg@x.edu",
            access::test_support::Role::Student,
        )
        .await;

        // 1. Course with a draft final grade -> 409 Conflict (`CourseHasFinalGrades`).
        let mut tx = pool.begin().await.unwrap();
        let graded = courses::create(
            &mut tx,
            &owner,
            InstitutionMode::University,
            CourseTitle::parse("Graded Finals").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        teaching::put_member(
            &mut tx,
            &owner,
            graded.id,
            student.user_id(),
            CourseRole::Student,
        )
        .await
        .unwrap();
        let periods = final_grades::list_periods(&mut tx, &owner, graded.id)
            .await
            .unwrap();
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            graded.id,
            periods[0].id,
            student.user_id(),
            FinalGradeInput {
                score: Some("88".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let mut tx = pool.begin().await.unwrap();
        let err = courses::delete(&mut tx, &owner, graded.id)
            .await
            .unwrap_err();
        assert!(
            matches!(err, LearningError::CourseHasFinalGrades),
            "expected CourseHasFinalGrades, got {err:?}"
        );
        assert_eq!(
            ApiError::from(err).into_response().status(),
            StatusCode::CONFLICT
        );
        tx.rollback().await.unwrap();

        // 2. Course with a published final grade -> also 409 Conflict (`CourseHasFinalGrades`).
        let mut tx = pool.begin().await.unwrap();
        publish_final_grades(&mut tx, &owner, graded.id, periods[0].id, None)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let mut tx = pool.begin().await.unwrap();
        let err = courses::delete(&mut tx, &owner, graded.id)
            .await
            .unwrap_err();
        assert!(
            matches!(err, LearningError::CourseHasFinalGrades),
            "{err:?}"
        );
        tx.rollback().await.unwrap();

        // 3. Course with empty periods including a `periods` rollup -> deletes and purges cleanly.
        let mut tx = pool.begin().await.unwrap();
        let empty_rollup = courses::create(
            &mut tx,
            &owner,
            InstitutionMode::School,
            CourseTitle::parse("Empty Rollup").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        apply_preset(&mut tx, &owner, empty_rollup.id, PeriodPreset::SchoolYear)
            .await
            .unwrap();
        courses::delete(&mut tx, &owner, empty_rollup.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let remaining_periods = sqlx::query_scalar!(
            r#"SELECT count(*) AS "count!" FROM final_grades.periods WHERE course_id = $1"#,
            empty_rollup.id
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(remaining_periods, 0);
    })
    .await;
}

#[tokio::test]
async fn concurrent_save_draft_and_courses_delete_serialize_via_lock_course_periods() {
    use crate::courses;
    use access::CourseRole;
    use common::PageParams;
    use final_grades::{FinalGradeInput, list_periods, save_draft};
    use teaching::{self, CourseTitle};
    use test_support::wait_until_blocked;
    use vumlo_config::{GradingScale, InstitutionMode};

    db_test(async |pool| {
        let owner = user_actor_with_role(
            &pool,
            "owner-conc-del-fg@x.edu",
            access::test_support::Role::Teacher,
        )
        .await;
        let student = user_actor_with_role(
            &pool,
            "student-conc-del-fg@x.edu",
            access::test_support::Role::Student,
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let course = courses::create(
            &mut tx,
            &owner,
            InstitutionMode::University,
            CourseTitle::parse("Concurrent Delete Finals").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        teaching::put_member(
            &mut tx,
            &owner,
            course.id,
            student.user_id(),
            CourseRole::Student,
        )
        .await
        .unwrap();
        let periods = list_periods(&mut tx, &owner, course.id).await.unwrap();
        let period_id = periods[0].id;
        tx.commit().await.unwrap();

        // In-flight `save_draft` holds `FOR SHARE` on the `final_grades.periods` row.
        let mut holder = pool.begin().await.unwrap();
        save_draft(
            &mut holder,
            &owner,
            GradingScale::Hundred,
            course.id,
            period_id,
            student.user_id(),
            FinalGradeInput {
                score: Some("91".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();

        let deleter = tokio::spawn({
            let (pool, owner, course_id) = (pool.clone(), owner.clone(), course.id);
            async move {
                let mut tx = pool.begin().await.unwrap();
                let res = courses::delete(&mut tx, &owner, course_id).await;
                if res.is_ok() {
                    tx.commit().await.unwrap();
                } else {
                    tx.rollback().await.unwrap();
                }
                res
            }
        });

        wait_until_blocked(&pool, &deleter).await;
        holder.commit().await.unwrap();

        let err = deleter.await.unwrap().unwrap_err();
        assert!(
            matches!(err, LearningError::CourseHasFinalGrades),
            "expected CourseHasFinalGrades, got {err:?}"
        );

        let mut conn = pool.acquire().await.unwrap();
        assert!(teaching::course_exists(&mut conn, course.id).await.unwrap());
        let board = final_grades::board(
            &mut conn,
            &owner,
            GradingScale::Hundred,
            course.id,
            PageParams::new(None, None).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(board.rows.len(), 1);
        assert_eq!(
            board.rows[0].cells[0].draft_score,
            Some("91".parse().unwrap())
        );
    })
    .await;
}

#[tokio::test]
async fn courses_templates_copy_and_remap_periods_and_university_fallback() {
    use crate::courses;
    use final_grades::{
        PeriodPreset, PeriodSource, UpdatePeriodPatch, apply_preset, list_periods, update_period,
    };
    use teaching::CourseTitle;
    use vumlo_config::InstitutionMode;

    db_test(async |pool| {
        let owner = user_actor_with_role(
            &pool,
            "owner-tpl-fg@x.edu",
            access::test_support::Role::Teacher,
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let source = courses::create(
            &mut tx,
            &owner,
            InstitutionMode::School,
            CourseTitle::parse("School Source").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let m1 = content::create_module(
            &mut tx,
            &owner,
            source.id,
            ContentTitle::parse("Unit 1").unwrap(),
            None,
        )
        .await
        .unwrap();
        let m2 = content::create_module(
            &mut tx,
            &owner,
            source.id,
            ContentTitle::parse("Unit 2").unwrap(),
            None,
        )
        .await
        .unwrap();
        let src_periods = apply_preset(&mut tx, &owner, source.id, PeriodPreset::SchoolYear)
            .await
            .unwrap();
        update_period(
            &mut tx,
            &owner,
            source.id,
            src_periods[0].id,
            UpdatePeriodPatch {
                module_ids: Some(vec![m1.id]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        update_period(
            &mut tx,
            &owner,
            source.id,
            src_periods[1].id,
            UpdatePeriodPatch {
                module_ids: Some(vec![m2.id]),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        // `make_template` copies periods and remaps module + source_period IDs.
        let template = courses::make_template(&mut tx, &owner, source.id, None)
            .await
            .unwrap();
        let tpl_tree = content::get_tree(&mut tx, &owner, template.id)
            .await
            .unwrap();
        let tpl_m1 = tpl_tree
            .iter()
            .find(|m| m.module.title == "Unit 1")
            .unwrap()
            .module
            .id;
        let tpl_m2 = tpl_tree
            .iter()
            .find(|m| m.module.title == "Unit 2")
            .unwrap()
            .module
            .id;
        assert_ne!(tpl_m1, m1.id);
        assert_ne!(tpl_m2, m2.id);

        let tpl_periods = list_periods(&mut tx, &owner, template.id).await.unwrap();
        assert_eq!(tpl_periods.len(), 3);
        assert_ne!(tpl_periods[0].id, src_periods[0].id);
        assert_ne!(tpl_periods[1].id, src_periods[1].id);
        assert_ne!(tpl_periods[2].id, src_periods[2].id);
        assert_eq!(tpl_periods[0].source, PeriodSource::Modules);
        assert_eq!(tpl_periods[0].module_ids, vec![tpl_m1]);
        assert_eq!(tpl_periods[1].source, PeriodSource::Modules);
        assert_eq!(tpl_periods[1].module_ids, vec![tpl_m2]);
        assert_eq!(tpl_periods[2].source, PeriodSource::Periods);
        assert_eq!(
            tpl_periods[2].source_period_ids,
            vec![tpl_periods[0].id, tpl_periods[1].id]
        );

        // `create_from_template` remaps module + source_period IDs onto the new course.
        let copied = courses::create_from_template(
            &mut tx,
            &owner,
            InstitutionMode::School,
            template.id,
            Some(CourseTitle::parse("Spring Copy").unwrap()),
            None,
            None,
        )
        .await
        .unwrap();
        let copy_tree = content::get_tree(&mut tx, &owner, copied.id).await.unwrap();
        let copy_m1 = copy_tree
            .iter()
            .find(|m| m.module.title == "Unit 1")
            .unwrap()
            .module
            .id;
        let copy_m2 = copy_tree
            .iter()
            .find(|m| m.module.title == "Unit 2")
            .unwrap()
            .module
            .id;
        assert_ne!(copy_m1, tpl_m1);
        assert_ne!(copy_m2, tpl_m2);

        let copy_periods = list_periods(&mut tx, &owner, copied.id).await.unwrap();
        assert_eq!(copy_periods.len(), 3);
        assert_ne!(copy_periods[0].id, tpl_periods[0].id);
        assert_ne!(copy_periods[1].id, tpl_periods[1].id);
        assert_ne!(copy_periods[2].id, tpl_periods[2].id);
        assert_eq!(copy_periods[0].module_ids, vec![copy_m1]);
        assert_eq!(copy_periods[1].module_ids, vec![copy_m2]);
        assert_eq!(
            copy_periods[2].source_period_ids,
            vec![copy_periods[0].id, copy_periods[1].id]
        );

        // 0-period course -> template stays 0 periods (never auto-creates "Final").
        let empty_school = courses::create(
            &mut tx,
            &owner,
            InstitutionMode::School,
            CourseTitle::parse("Empty School").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let empty_tpl = courses::make_template(&mut tx, &owner, empty_school.id, None)
            .await
            .unwrap();
        assert!(
            list_periods(&mut tx, &owner, empty_tpl.id)
                .await
                .unwrap()
                .is_empty()
        );

        // From 0-period template: School stays 0 periods, University gets default "Final".
        let from_empty_school = courses::create_from_template(
            &mut tx,
            &owner,
            InstitutionMode::School,
            empty_tpl.id,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert!(
            list_periods(&mut tx, &owner, from_empty_school.id)
                .await
                .unwrap()
                .is_empty()
        );

        let from_empty_uni = courses::create_from_template(
            &mut tx,
            &owner,
            InstitutionMode::University,
            empty_tpl.id,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let fallback = list_periods(&mut tx, &owner, from_empty_uni.id)
            .await
            .unwrap();
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].title, "Final");
        assert_eq!(fallback[0].source, PeriodSource::WholeCourse);

        tx.commit().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn courses_export_appends_published_final_grades_and_ignores_drafts() {
    use crate::courses;
    use access::CourseRole;
    use final_grades::{
        CreatePeriodInput, FinalGradeInput, FinalStatus, PeriodSource, create_period, list_periods,
        publish_final_grades, save_draft,
    };
    use gradebook::GradebookError;
    use gradebook::export::{Value, table_with_finals};
    use teaching::{self, CourseTitle};
    use vumlo_config::{GradingScale, InstitutionMode};

    db_test(async |pool| {
        let owner = user_actor_with_role(
            &pool,
            "owner-export-fg@x.edu",
            access::test_support::Role::Teacher,
        )
        .await;
        let outsider = user_actor_with_role(
            &pool,
            "outsider-export-fg@x.edu",
            access::test_support::Role::Teacher,
        )
        .await;
        let s1 = user_actor_with_role(
            &pool,
            "s1-export-fg@x.edu",
            access::test_support::Role::Student,
        )
        .await;
        let s2 = user_actor_with_role(
            &pool,
            "s2-export-fg@x.edu",
            access::test_support::Role::Student,
        )
        .await;
        let s3 = user_actor_with_role(
            &pool,
            "s3-export-fg@x.edu",
            access::test_support::Role::Student,
        )
        .await;
        let s4 = user_actor_with_role(
            &pool,
            "s4-export-fg@x.edu",
            access::test_support::Role::Student,
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let course = courses::create(
            &mut tx,
            &owner,
            InstitutionMode::University,
            CourseTitle::parse("Export Finals Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        courses::publish(&mut tx, &owner, course.id).await.unwrap();
        for student in [&s1, &s2, &s3, &s4] {
            teaching::put_member(
                &mut tx,
                &owner,
                course.id,
                student.user_id(),
                CourseRole::Student,
            )
            .await
            .unwrap();
        }
        let sem1 = create_period(
            &mut tx,
            &owner,
            course.id,
            CreatePeriodInput {
                title: "Semester 1".to_owned(),
                source: PeriodSource::WholeCourse,
                module_ids: vec![],
                source_period_ids: vec![],
            },
        )
        .await
        .unwrap();
        let periods = list_periods(&mut tx, &owner, course.id).await.unwrap();
        assert_eq!(periods.len(), 2);
        let final_period = &periods[0];
        assert_eq!(final_period.title, "Final");

        // Publish numeric score 95 for s1 in "Final", then overwrite draft with 99 (must stay 95 in export).
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            final_period.id,
            s1.user_id(),
            FinalGradeInput {
                score: Some("95".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();
        // Publish Passed for s3 and Failed for s4 in "Final".
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            final_period.id,
            s3.user_id(),
            FinalGradeInput {
                score: None,
                status: Some(FinalStatus::Passed),
                comment: None,
            },
        )
        .await
        .unwrap();
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            final_period.id,
            s4.user_id(),
            FinalGradeInput {
                score: None,
                status: Some(FinalStatus::Failed),
                comment: None,
            },
        )
        .await
        .unwrap();
        publish_final_grades(&mut tx, &owner, course.id, final_period.id, None)
            .await
            .unwrap();

        // Now save unpublished drafts: 99 over s1's published 95, and 77 for s2 (never published).
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            final_period.id,
            s1.user_id(),
            FinalGradeInput {
                score: Some("99".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            final_period.id,
            s2.user_id(),
            FinalGradeInput {
                score: Some("77".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();

        // Publish Exempt for s1 and NotAttested for s2 in "Semester 1"; leave s3 draft-only.
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            sem1.id,
            s1.user_id(),
            FinalGradeInput {
                score: None,
                status: Some(FinalStatus::Exempt),
                comment: None,
            },
        )
        .await
        .unwrap();
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            sem1.id,
            s2.user_id(),
            FinalGradeInput {
                score: None,
                status: Some(FinalStatus::NotAttested),
                comment: None,
            },
        )
        .await
        .unwrap();
        publish_final_grades(&mut tx, &owner, course.id, sem1.id, None)
            .await
            .unwrap();
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            sem1.id,
            s3.user_id(),
            FinalGradeInput {
                score: Some("81".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();

        tx.commit().await.unwrap();

        let mut tx = pool.begin().await.unwrap();
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await
            .unwrap();
        let (snapshot, final_columns, final_rows) =
            courses::export_parts(&mut tx, &owner, true, course.id)
                .await
                .unwrap();
        let table = table_with_finals(
            &snapshot.columns,
            snapshot.layout.as_ref(),
            &snapshot.rows,
            &final_columns,
            &final_rows,
        );
        assert_eq!(
            &table.header[table.header.len() - 4..],
            ["Passed", "Final", "Final: Semester 1", "Note"]
        );

        let row_for = |student: &Actor| -> &[Value] {
            let idx = snapshot
                .rows
                .iter()
                .position(|r| r.user_id == student.user_id())
                .expect("student in snapshot");
            &table.rows[idx]
        };
        let tail = |student: &Actor| -> &[Value] {
            let r = row_for(student);
            &r[r.len() - 3..]
        };

        assert_eq!(
            tail(&s1),
            [
                Value::Number("95".parse().unwrap()),
                Value::Text("Exempt".to_owned()),
                Value::Blank,
            ],
            "published 95 must appear and unpublished draft 99 must be ignored"
        );
        assert_eq!(
            tail(&s2),
            [
                Value::Blank,
                Value::Text("Not attested".to_owned()),
                Value::Blank,
            ],
            "unpublished draft 77 in Final must be Blank"
        );
        assert_eq!(
            tail(&s3),
            [Value::Text("Passed".to_owned()), Value::Blank, Value::Blank,],
            "unpublished draft 81 in Semester 1 must be Blank"
        );
        assert_eq!(
            tail(&s4),
            [Value::Text("Failed".to_owned()), Value::Blank, Value::Blank,]
        );

        // Twelve-point scale (`with_totals = false`) still appends final columns right before "Note".
        let (snap_twelve, cols_twelve, rows_twelve) =
            courses::export_parts(&mut tx, &owner, false, course.id)
                .await
                .unwrap();
        let table_twelve = table_with_finals(
            &snap_twelve.columns,
            snap_twelve.layout.as_ref(),
            &snap_twelve.rows,
            &cols_twelve,
            &rows_twelve,
        );
        assert_eq!(
            table_twelve.header,
            ["Surname", "Name", "Final", "Final: Semester 1", "Note"]
        );

        // Full XLSX export succeeds and produces a zip archive (`PK`).
        let (title, bytes) = courses::export_gradebook(&mut tx, &owner, true, course.id)
            .await
            .unwrap();
        assert_eq!(title, "Export Finals Course");
        assert_eq!(&bytes[..2], b"PK");

        // Student cannot export (403 Forbidden from gradebook::export_snapshot before reading final_grades).
        let err = courses::export_gradebook(&mut tx, &s1, true, course.id)
            .await
            .unwrap_err();
        assert!(
            matches!(err, LearningError::Gradebook(GradebookError::Forbidden(_))),
            "expected Forbidden, got {err:?}"
        );
        // Outsider gets CourseNotFound (404).
        let outsider_err = courses::export_gradebook(&mut tx, &outsider, true, course.id)
            .await
            .unwrap_err();
        assert!(
            matches!(
                outsider_err,
                LearningError::Gradebook(GradebookError::CourseNotFound)
            ),
            "expected CourseNotFound, got {outsider_err:?}"
        );

        tx.commit().await.unwrap();
    })
    .await;
}
