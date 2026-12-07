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

async fn user_actor_with_role(pool: &PgPool, email: &str, role: common::Role) -> Actor {
    let hash = auth::hash_password("irrelevant").await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let user = auth::create_user_unaudited_for_tests(
        &mut tx,
        auth::NewUser {
            email: auth::Email::parse(email).unwrap(),
            name: auth::PersonName::name("Test").unwrap(),
            surname: auth::PersonName::surname("User").unwrap(),
            role,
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
        let owner = user_actor_with_role(&pool, "owner-create@x.edu", common::Role::Teacher).await;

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
        let owner = user_actor_with_role(&pool, "owner-del-fg@x.edu", common::Role::Teacher).await;
        let student =
            user_actor_with_role(&pool, "student-del-fg@x.edu", common::Role::Student).await;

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

        let remaining_periods: i64 =
            sqlx::query_scalar("SELECT count(*) FROM final_grades.periods WHERE course_id = $1")
                .bind(empty_rollup.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(remaining_periods, 0);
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
        let owner = user_actor_with_role(&pool, "owner-tpl-fg@x.edu", common::Role::Teacher).await;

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
