use std::sync::LazyLock;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde_json::Map;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::tests::{create_item, db_test, kind};
use crate::{LearningError, courses, items};
use access::test_support::Role;
use access::{Actor, CourseRole};
use activity::{EffectiveProfiles, MaxPoints, types::no_submission};
use auth::{self, Email, NewUser, PersonName};
use common::ApiError;
use content::{
    self, Assignment, CompletionPolicyInput, CompletionPolicyKind, ContentTitle, ItemPatch,
    ItemRules, NewItemInput, SubmissionSettings,
};
use gradebook::{GradeInput, SettingsPatch, Students, publish_grades, save_grade};
use progress::{self, CompletionMode, ProgressError};
use teaching::{self, CourseTitle};
use test_support::wait_until_blocked;
use vumlo_config::{GradingScale, InstitutionMode};

static PROFILES: LazyLock<EffectiveProfiles> = LazyLock::new(EffectiveProfiles::unrestricted);

fn rules() -> ItemRules<'static> {
    ItemRules {
        scale: GradingScale::Hundred,
        profiles: &PROFILES,
    }
}

async fn user_actor(pool: &PgPool, email: &str, role: Role) -> Actor {
    let hash = auth::hash_password("irrelevant").await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let user = auth::create_user_unaudited_for_tests(
        &mut tx,
        NewUser {
            email: Email::parse(email).unwrap(),
            name: PersonName::name("Test").unwrap(),
            surname: PersonName::surname("User").unwrap(),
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

async fn outbox_count(pool: &PgPool, kind: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM events.outbox WHERE type = $1")
        .bind(kind)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn item_completion_state(
    pool: &PgPool,
    item_id: Uuid,
    student_id: Uuid,
) -> Option<(
    Option<chrono::DateTime<chrono::Utc>>,
    Option<chrono::DateTime<chrono::Utc>>,
)> {
    sqlx::query(
        "SELECT completed_at, completed_announced_at
         FROM content.facts
         WHERE item_id = $1 AND student_id = $2",
    )
    .bind(item_id)
    .bind(student_id)
    .fetch_optional(pool)
    .await
    .unwrap()
    .map(|row| (row.get("completed_at"), row.get("completed_announced_at")))
}

async fn course_completion_state(
    pool: &PgPool,
    course_id: Uuid,
    student_id: Uuid,
) -> Option<(
    Option<chrono::DateTime<chrono::Utc>>,
    Option<chrono::DateTime<chrono::Utc>>,
)> {
    sqlx::query(
        "SELECT completed_at, completed_announced_at
         FROM progress.course_completions
         WHERE course_id = $1 AND student_id = $2",
    )
    .bind(course_id)
    .bind(student_id)
    .fetch_optional(pool)
    .await
    .unwrap()
    .map(|row| (row.get("completed_at"), row.get("completed_announced_at")))
}

#[tokio::test]
async fn clearing_pass_mark_while_all_tracked_and_pass_mark_active_returns_409() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-pm-guard@x.edu", Role::Teacher).await;
        let student = user_actor(&pool, "student-pm-guard@x.edu", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("PassMark Guard").unwrap(),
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
        courses::update_gradebook_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            SettingsPatch {
                target: Some("100".into()),
                pass_mark: Some(Some("60".into())),
                layout: None,
            },
        )
        .await
        .unwrap();
        progress::update_completion_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            CompletionMode::AllTrackedAndPassMark,
        )
        .await
        .unwrap();
        courses::publish(&mut tx, &owner, course.id).await.unwrap();
        tx.commit().await.unwrap();

        let recheck_before = outbox_count(&pool, "course.progress_recheck").await;

        // Unauthorized caller receives 403, not 409.
        let mut tx = pool.begin().await.unwrap();
        let denied = courses::update_gradebook_settings(
            &mut tx,
            &student,
            GradingScale::Hundred,
            course.id,
            SettingsPatch {
                target: Some("100".into()),
                pass_mark: Some(None),
                layout: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(
            ApiError::from(denied).into_response().status(),
            StatusCode::FORBIDDEN
        );
        tx.rollback().await.unwrap();

        // Owner clearing pass_mark receives PassMarkRequiredForCompletion (409).
        let mut tx = pool.begin().await.unwrap();
        let err = courses::update_gradebook_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            SettingsPatch {
                target: Some("100".into()),
                pass_mark: Some(None),
                layout: None,
            },
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, LearningError::PassMarkRequiredForCompletion),
            "{err:?}"
        );
        assert_eq!(
            ApiError::from(err).into_response().status(),
            StatusCode::CONFLICT
        );
        tx.rollback().await.unwrap();

        let mut conn = pool.acquire().await.unwrap();
        assert_eq!(
            gradebook::course_pass_mark(&mut conn, GradingScale::Hundred, course.id)
                .await
                .unwrap(),
            Some("60".parse().unwrap())
        );
        assert_eq!(
            outbox_count(&pool, "course.progress_recheck").await,
            recheck_before
        );

        // Updating pass_mark to another non-null value succeeds and emits CourseProgressRecheck.
        let mut tx = pool.begin().await.unwrap();
        let updated = courses::update_gradebook_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            SettingsPatch {
                target: Some("100".into()),
                pass_mark: Some(Some("70".into())),
                layout: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(updated.pass_mark, Some("70".parse().unwrap()));
        assert_eq!(
            outbox_count(&pool, "course.progress_recheck").await,
            recheck_before + 1
        );
    })
    .await;
}

#[tokio::test]
async fn sync_pair_after_grade_publish_evaluates_item_and_course_completion() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-sync@x.edu", Role::Teacher).await;
        let student = user_actor(&pool, "student-sync@x.edu", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Sync Pair").unwrap(),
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
        let module = content::create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("Week 1").unwrap(),
            None,
        )
        .await
        .unwrap();
        content::publish_module(&mut tx, &owner, module.id, false)
            .await
            .unwrap();
        let item = items::create_item(
            &mut tx,
            &owner,
            rules(),
            module.id,
            NewItemInput::assignment(
                ContentTitle::parse("Exam").unwrap(),
                None,
                Assignment {
                    assignment_type: kind(no_submission::ID),
                    config: Map::new(),
                    max_points: MaxPoints::parse("100").unwrap(),
                    is_bonus: false,
                    settings: SubmissionSettings::default(),
                    class_on: None,
                },
            )
            .with_completion_policy(Some(CompletionPolicyInput {
                kind: CompletionPolicyKind::ScoreAtLeast,
                points: Some("70".into()),
            })),
        )
        .await
        .unwrap();
        content::publish_item(&mut tx, &owner, item.id)
            .await
            .unwrap();
        courses::publish(&mut tx, &owner, course.id).await.unwrap();
        tx.commit().await.unwrap();

        // Draft grade does not trigger sync_pair or completion.
        let mut tx = pool.begin().await.unwrap();
        save_grade(
            &mut tx,
            &owner,
            item.id,
            student.user_id(),
            GradeInput {
                score: Some("80".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(
            item_completion_state(&pool, item.id, student.user_id()).await,
            None
        );
        assert_eq!(
            course_completion_state(&pool, course.id, student.user_id()).await,
            None
        );

        // Publishing grade emits GradePublicationChanged -> sync_pair evaluates item and course completion.
        let mut tx = pool.begin().await.unwrap();
        publish_grades(&mut tx, &owner, item.id, Students::All)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let (item_completed, item_announced) =
            item_completion_state(&pool, item.id, student.user_id())
                .await
                .unwrap();
        assert!(item_completed.is_some());
        assert!(item_announced.is_some());
        let (course_completed, course_announced) =
            course_completion_state(&pool, course.id, student.user_id())
                .await
                .unwrap();
        assert!(course_completed.is_some());
        assert!(course_announced.is_some());
        assert_eq!(outbox_count(&pool, "activity.completed").await, 1);
        assert_eq!(outbox_count(&pool, "course.completed").await, 1);

        let mut conn = pool.acquire().await.unwrap();
        let summary = progress::my_progress(&mut conn, &student, GradingScale::Hundred, course.id)
            .await
            .unwrap();
        assert!(summary.course_completed);
        assert_eq!(summary.completed_count, 1);
        assert_eq!(summary.total_count, 1);

        // Lowering published score below threshold clears both item and course completed_at.
        let mut tx = pool.begin().await.unwrap();
        save_grade(
            &mut tx,
            &owner,
            item.id,
            student.user_id(),
            GradeInput {
                score: Some("50".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        publish_grades(&mut tx, &owner, item.id, Students::All)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let (item_completed_after, item_announced_after) =
            item_completion_state(&pool, item.id, student.user_id())
                .await
                .unwrap();
        assert!(item_completed_after.is_none());
        assert_eq!(item_announced_after, item_announced);
        let (course_completed_after, course_announced_after) =
            course_completion_state(&pool, course.id, student.user_id())
                .await
                .unwrap();
        assert!(course_completed_after.is_none());
        assert_eq!(course_announced_after, course_announced);
        assert_eq!(outbox_count(&pool, "activity.completed").await, 1);
        assert_eq!(outbox_count(&pool, "course.completed").await, 1);
    })
    .await;
}

#[tokio::test]
async fn mark_done_and_unmark_done_flow_updates_item_and_course_completion() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-mark@x.edu", Role::Teacher).await;
        let student = user_actor(&pool, "student-mark@x.edu", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Mark Flow").unwrap(),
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
        let module = content::create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("Week 1").unwrap(),
            None,
        )
        .await
        .unwrap();
        content::publish_module(&mut tx, &owner, module.id, false)
            .await
            .unwrap();
        let l1 = create_item(
            &mut tx,
            &owner,
            rules(),
            module.id,
            ContentTitle::parse("L1").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let l2 = create_item(
            &mut tx,
            &owner,
            rules(),
            module.id,
            ContentTitle::parse("L2").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        content::publish_item(&mut tx, &owner, l1.id).await.unwrap();
        content::publish_item(&mut tx, &owner, l2.id).await.unwrap();
        courses::publish(&mut tx, &owner, course.id).await.unwrap();
        tx.commit().await.unwrap();

        // Mark first item -> item done, course incomplete.
        let mut tx = pool.begin().await.unwrap();
        items::mark_done(&mut tx, &student, GradingScale::Hundred, l1.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(
            item_completion_state(&pool, l1.id, student.user_id())
                .await
                .unwrap()
                .0
                .is_some()
        );
        assert_eq!(
            course_completion_state(&pool, course.id, student.user_id()).await,
            None
        );
        assert_eq!(outbox_count(&pool, "activity.completed").await, 1);
        assert_eq!(outbox_count(&pool, "course.completed").await, 0);

        // Mark second item -> course completes and emits course.completed once.
        let mut tx = pool.begin().await.unwrap();
        items::mark_done(&mut tx, &student, GradingScale::Hundred, l2.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let (course_completed, course_announced) =
            course_completion_state(&pool, course.id, student.user_id())
                .await
                .unwrap();
        assert!(course_completed.is_some());
        assert!(course_announced.is_some());
        assert_eq!(outbox_count(&pool, "activity.completed").await, 2);
        assert_eq!(outbox_count(&pool, "course.completed").await, 1);

        // Unmark second item -> both item and course completed_at clear, announced_at kept.
        let mut tx = pool.begin().await.unwrap();
        items::unmark_done(&mut tx, &student, GradingScale::Hundred, l2.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(
            item_completion_state(&pool, l2.id, student.user_id())
                .await
                .unwrap()
                .0
                .is_none()
        );
        let (after_unmark, announced_after_unmark) =
            course_completion_state(&pool, course.id, student.user_id())
                .await
                .unwrap();
        assert!(after_unmark.is_none());
        assert_eq!(announced_after_unmark, course_announced);

        // Re-mark second item -> completes again without duplicate events.
        let mut tx = pool.begin().await.unwrap();
        items::mark_done(&mut tx, &student, GradingScale::Hundred, l2.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(
            course_completion_state(&pool, course.id, student.user_id())
                .await
                .unwrap()
                .0
                .is_some()
        );
        assert_eq!(outbox_count(&pool, "activity.completed").await, 2);
        assert_eq!(outbox_count(&pool, "course.completed").await, 1);
    })
    .await;
}

#[tokio::test]
async fn progress_recheck_worker_lifecycle_copy_purge_and_rebuild_facts() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-recheck@x.edu", Role::Teacher).await;
        let student = user_actor(&pool, "student-recheck@x.edu", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Recheck").unwrap(),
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
        let module = content::create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("Week 1").unwrap(),
            None,
        )
        .await
        .unwrap();
        content::publish_module(&mut tx, &owner, module.id, false)
            .await
            .unwrap();
        let l1 = create_item(
            &mut tx,
            &owner,
            rules(),
            module.id,
            ContentTitle::parse("L1").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let l2 = create_item(
            &mut tx,
            &owner,
            rules(),
            module.id,
            ContentTitle::parse("L2").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        content::publish_item(&mut tx, &owner, l1.id).await.unwrap();
        content::publish_item(&mut tx, &owner, l2.id).await.unwrap();
        courses::publish(&mut tx, &owner, course.id).await.unwrap();
        items::mark_done(&mut tx, &student, GradingScale::Hundred, l1.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        assert_eq!(
            course_completion_state(&pool, course.id, student.user_id()).await,
            None
        );

        // Changing l2 completion_policy to None emits CourseProgressRecheck; worker completes course.
        let mut tx = pool.begin().await.unwrap();
        items::update_item(
            &mut tx,
            &owner,
            rules(),
            l2.id,
            ItemPatch {
                completion_policy: Some(CompletionPolicyInput {
                    kind: CompletionPolicyKind::None,
                    points: None,
                }),
                ..ItemPatch::default()
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let handlers = crate::event_handlers(pool.clone(), GradingScale::Hundred);
        while events::process_once(&pool, &handlers).await.unwrap() > 0 {}

        assert!(
            course_completion_state(&pool, course.id, student.user_id())
                .await
                .unwrap()
                .0
                .is_some()
        );
        assert_eq!(outbox_count(&pool, "course.completed").await, 1);

        // Template copy preserves completion mode, and delete purges progress rows.
        let mut tx = pool.begin().await.unwrap();
        progress::update_completion_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            CompletionMode::Off,
        )
        .await
        .unwrap();
        let template = courses::make_template(&mut tx, &owner, course.id, None)
            .await
            .unwrap();
        let copy = courses::create_from_template(
            &mut tx,
            &owner,
            InstitutionMode::University,
            template.id,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            progress::course_mode(&mut tx, template.id).await.unwrap(),
            CompletionMode::Off
        );
        assert_eq!(
            progress::course_mode(&mut tx, copy.id).await.unwrap(),
            CompletionMode::Off
        );
        tx.commit().await.unwrap();

        // Worker processes Off-mode recheck and clears course completed_at.
        while events::process_once(&pool, &handlers).await.unwrap() > 0 {}
        assert!(
            course_completion_state(&pool, course.id, student.user_id())
                .await
                .unwrap()
                .0
                .is_none()
        );

        // Switch course back to AllTracked and rebuild_facts restores completed_at without emitting events.
        let mut tx = pool.begin().await.unwrap();
        progress::update_completion_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            CompletionMode::AllTracked,
        )
        .await
        .unwrap();
        crate::rebuild_facts(&mut tx, GradingScale::Hundred, Some(course.id))
            .await
            .unwrap();
        tx.commit().await.unwrap();

        assert!(
            course_completion_state(&pool, course.id, student.user_id())
                .await
                .unwrap()
                .0
                .is_some()
        );
        assert_eq!(outbox_count(&pool, "course.completed").await, 1);

        // Delete empty copy course exercises progress::purge_course.
        let mut tx = pool.begin().await.unwrap();
        courses::delete(&mut tx, &owner, copy.id).await.unwrap();
        tx.commit().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn concurrent_pass_mark_clear_and_mode_enable_serialize_via_lock_settings() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-lock-settings@x.edu", Role::Teacher).await;

        let mut tx = pool.begin().await.unwrap();
        let course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Lock Settings").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        courses::update_gradebook_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            SettingsPatch {
                target: Some("100".into()),
                pass_mark: Some(Some("60".into())),
                layout: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        // 1. Enabling AllTrackedAndPassMark holds lock_settings -> concurrent pass_mark clear waits and fails 409.
        let mut first = pool.begin().await.unwrap();
        progress::update_completion_settings(
            &mut first,
            &owner,
            GradingScale::Hundred,
            course.id,
            CompletionMode::AllTrackedAndPassMark,
        )
        .await
        .unwrap();
        let second = tokio::spawn({
            let (pool, owner, course_id) = (pool.clone(), owner.clone(), course.id);
            async move {
                let mut tx = pool.begin().await.unwrap();
                let res = courses::update_gradebook_settings(
                    &mut tx,
                    &owner,
                    GradingScale::Hundred,
                    course_id,
                    SettingsPatch {
                        target: Some("100".into()),
                        pass_mark: Some(None),
                        layout: None,
                    },
                )
                .await;
                if res.is_ok() {
                    tx.commit().await.unwrap();
                }
                res
            }
        });
        wait_until_blocked(&pool, &second).await;
        first.commit().await.unwrap();

        let clear_err = second.await.unwrap().unwrap_err();
        assert!(
            matches!(clear_err, LearningError::PassMarkRequiredForCompletion),
            "{clear_err:?}"
        );
        let mut conn = pool.acquire().await.unwrap();
        assert_eq!(
            gradebook::course_pass_mark(&mut conn, GradingScale::Hundred, course.id)
                .await
                .unwrap(),
            Some("60".parse().unwrap())
        );
        assert_eq!(
            progress::course_mode(&mut conn, course.id).await.unwrap(),
            CompletionMode::AllTrackedAndPassMark
        );
        drop(conn);

        // 2. Clearing pass_mark holds lock_settings -> concurrent mode enable waits and fails 422.
        let mut tx = pool.begin().await.unwrap();
        progress::update_completion_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            CompletionMode::AllTracked,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let mut first = pool.begin().await.unwrap();
        courses::update_gradebook_settings(
            &mut first,
            &owner,
            GradingScale::Hundred,
            course.id,
            SettingsPatch {
                target: Some("100".into()),
                pass_mark: Some(None),
                layout: None,
            },
        )
        .await
        .unwrap();
        let second = tokio::spawn({
            let (pool, owner, course_id) = (pool.clone(), owner.clone(), course.id);
            async move {
                let mut tx = pool.begin().await.unwrap();
                let res = progress::update_completion_settings(
                    &mut tx,
                    &owner,
                    GradingScale::Hundred,
                    course_id,
                    CompletionMode::AllTrackedAndPassMark,
                )
                .await;
                if res.is_ok() {
                    tx.commit().await.unwrap();
                }
                res
            }
        });
        wait_until_blocked(&pool, &second).await;
        first.commit().await.unwrap();

        let mode_err = second.await.unwrap().unwrap_err();
        assert!(
            matches!(mode_err, ProgressError::InvalidMode { field: "mode", .. }),
            "{mode_err:?}"
        );
        let mut conn = pool.acquire().await.unwrap();
        assert_eq!(
            gradebook::course_pass_mark(&mut conn, GradingScale::Hundred, course.id)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            progress::course_mode(&mut conn, course.id).await.unwrap(),
            CompletionMode::AllTracked
        );
    })
    .await;
}
