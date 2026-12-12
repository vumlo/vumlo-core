use chrono::{DateTime, Utc};
use serde_json::Map;
use sqlx::types::Decimal;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use access::test_support::Role;
use access::{AccessError, Actor, CourseRole};
use activity::{
    EffectiveProfiles, MaxPoints,
    types::{lecture, text},
};
use auth::{self, Email, NewUser, PersonName};
use content::{
    Assignment, CompletionPolicyInput, CompletionPolicyKind, ContentTitle, FactScope, ItemRules,
    NewItemInput, SourceFact, begin_create_item, create_module, evaluate_item_completion,
    finish_create_item, lock_facts, mark_done, publish_item, publish_module, replace_source_facts,
    unmark_done,
};
use files::FileVerdict;
use gradebook::{GradeInput, SettingsPatch, Students, publish_grades, save_grade, update_settings};
use teaching::{
    CourseTitle, archive_course, create_course, new_course_from_template, new_template,
    publish_course, put_member, remove_member,
};
use vumlo_config::GradingScale;

use super::*;
use crate::ProgressFilterStatus;

async fn db_test(body: impl AsyncFnOnce(PgPool)) {
    events::testing::ensure_installed(events::Subscribers::new);
    activity::ensure_installed(|| activity::types::builtin_types().unwrap());
    test_support::db_test(body).await;
}

fn dec(raw: &str) -> Decimal {
    raw.parse().expect("valid decimal")
}

async fn user_actor(pool: &PgPool, email: &str, name: &str, surname: &str, role: Role) -> Actor {
    let hash = auth::hash_password("irrelevant").await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let user = auth::create_user_unaudited_for_tests(
        &mut tx,
        NewUser {
            email: Email::parse(email).unwrap(),
            name: PersonName::name(name).unwrap(),
            surname: PersonName::surname(surname).unwrap(),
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

async fn create_lecture(
    conn: &mut PgConnection,
    owner: &Actor,
    module_id: Uuid,
    title: &str,
    policy: Option<CompletionPolicyInput>,
    publish: bool,
) -> Uuid {
    let profiles = EffectiveProfiles::unrestricted();
    let rules = ItemRules {
        scale: GradingScale::Hundred,
        profiles: &profiles,
    };
    let input = NewItemInput::resource(
        ContentTitle::parse(title).unwrap(),
        activity::get(lecture::ID).unwrap(),
        None,
    )
    .with_completion_policy(policy);
    let creation = begin_create_item(conn, owner, rules, module_id, input)
        .await
        .unwrap();
    let item = finish_create_item(conn, owner, creation, &FileVerdict::default())
        .await
        .unwrap();
    if publish {
        publish_item(conn, owner, item.id).await.unwrap();
    }
    item.id
}

async fn create_assignment(
    conn: &mut PgConnection,
    owner: &Actor,
    module_id: Uuid,
    title: &str,
    max_points: &str,
    policy: Option<CompletionPolicyInput>,
    publish: bool,
) -> Uuid {
    let profiles = EffectiveProfiles::unrestricted();
    let rules = ItemRules {
        scale: GradingScale::Hundred,
        profiles: &profiles,
    };
    let input = NewItemInput::assignment(
        ContentTitle::parse(title).unwrap(),
        None,
        Assignment {
            assignment_type: activity::get_graded(text::ID).unwrap(),
            config: Map::new(),
            max_points: MaxPoints::parse(max_points).unwrap(),
            is_bonus: false,
            settings: Default::default(),
            class_on: None,
        },
    )
    .with_completion_policy(policy);
    let creation = begin_create_item(conn, owner, rules, module_id, input)
        .await
        .unwrap();
    let item = finish_create_item(conn, owner, creation, &FileVerdict::default())
        .await
        .unwrap();
    if publish {
        publish_item(conn, owner, item.id).await.unwrap();
    }
    item.id
}

async fn outbox_count(pool: &PgPool, kind: &str) -> i64 {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM events.outbox WHERE type = $1"#,
        kind
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn completion_row(
    pool: &PgPool,
    course_id: Uuid,
    student_id: Uuid,
) -> Option<(Option<DateTime<Utc>>, Option<DateTime<Utc>>)> {
    sqlx::query!(
        "SELECT completed_at, completed_announced_at
         FROM progress.course_completions
         WHERE course_id = $1 AND student_id = $2",
        course_id,
        student_id
    )
    .fetch_optional(pool)
    .await
    .unwrap()
    .map(|r| (r.completed_at, r.completed_announced_at))
}

#[tokio::test]
async fn evaluate_student_emits_once_across_unmark_remark_and_respects_off_mode() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-eval@x.edu", "Ada", "Owner", Role::Teacher).await;
        let student = user_actor(&pool, "s-eval@x.edu", "Grace", "Hopper", Role::Student).await;
        let assistant = user_actor(&pool, "a-eval@x.edu", "Alan", "Turing", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Eval Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        put_member(
            &mut tx,
            &owner,
            course.id,
            student.user_id(),
            CourseRole::Student,
        )
        .await
        .unwrap();
        put_member(
            &mut tx,
            &owner,
            course.id,
            assistant.user_id(),
            CourseRole::Assistant,
        )
        .await
        .unwrap();
        let module = create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("Module 1").unwrap(),
            None,
        )
        .await
        .unwrap();
        publish_module(&mut tx, &owner, module.id, false)
            .await
            .unwrap();
        let l1 = create_lecture(&mut tx, &owner, module.id, "L1", None, true).await;
        let l2 = create_lecture(&mut tx, &owner, module.id, "L2", None, true).await;
        // Untracked item (`none`) and draft item do not block completion.
        let _none_item = create_lecture(
            &mut tx,
            &owner,
            module.id,
            "Optional",
            Some(CompletionPolicyInput {
                kind: CompletionPolicyKind::None,
                points: None,
            }),
            true,
        )
        .await;
        let _draft_item = create_lecture(&mut tx, &owner, module.id, "Draft", None, false).await;

        // While course is still a draft, evaluate_student skips it cleanly.
        evaluate_student(&mut tx, GradingScale::Hundred, course.id, student.user_id())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(outbox_count(&pool, "course.completed").await, 0);

        // Publish course, mark l1 then l2.
        let mut tx = pool.begin().await.unwrap();
        publish_course(&mut tx, &owner, course.id).await.unwrap();
        mark_done(&mut tx, &student, l1).await.unwrap();
        evaluate_student(&mut tx, GradingScale::Hundred, course.id, student.user_id())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(
            completion_row(&pool, course.id, student.user_id())
                .await
                .is_none()
        );
        assert_eq!(outbox_count(&pool, "course.completed").await, 0);

        let mut tx = pool.begin().await.unwrap();
        mark_done(&mut tx, &student, l2).await.unwrap();
        evaluate_student(&mut tx, GradingScale::Hundred, course.id, student.user_id())
            .await
            .unwrap();
        // Assistant is never evaluated or announced.
        evaluate_student(
            &mut tx,
            GradingScale::Hundred,
            course.id,
            assistant.user_id(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let (completed_at, announced_at) = completion_row(&pool, course.id, student.user_id())
            .await
            .unwrap();
        assert!(completed_at.is_some());
        assert!(announced_at.is_some());
        assert!(
            completion_row(&pool, course.id, assistant.user_id())
                .await
                .is_none()
        );
        assert_eq!(outbox_count(&pool, "course.completed").await, 1);

        // Unmark l2 -> completed_at clears, announced_at stays.
        let mut tx = pool.begin().await.unwrap();
        unmark_done(&mut tx, &student, l2).await.unwrap();
        evaluate_student(&mut tx, GradingScale::Hundred, course.id, student.user_id())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let (completed_after_unmark, announced_after_unmark) =
            completion_row(&pool, course.id, student.user_id())
                .await
                .unwrap();
        assert!(completed_after_unmark.is_none());
        assert_eq!(announced_after_unmark, announced_at);

        // Re-mark l2 -> completed_at returns, CourseCompleted does NOT emit again.
        let mut tx = pool.begin().await.unwrap();
        mark_done(&mut tx, &student, l2).await.unwrap();
        evaluate_student(&mut tx, GradingScale::Hundred, course.id, student.user_id())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let (completed_after_remark, announced_after_remark) =
            completion_row(&pool, course.id, student.user_id())
                .await
                .unwrap();
        assert!(completed_after_remark.is_some());
        assert_eq!(announced_after_remark, announced_at);
        assert_eq!(outbox_count(&pool, "course.completed").await, 1);

        // Switch to Off -> completed_at clears, announced_at stays, no event.
        let mut tx = pool.begin().await.unwrap();
        update_completion_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            CompletionMode::Off,
        )
        .await
        .unwrap();
        evaluate_student(&mut tx, GradingScale::Hundred, course.id, student.user_id())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let (completed_in_off, announced_in_off) =
            completion_row(&pool, course.id, student.user_id())
                .await
                .unwrap();
        assert!(completed_in_off.is_none());
        assert_eq!(announced_in_off, announced_at);
        assert_eq!(outbox_count(&pool, "course.completed").await, 1);
    })
    .await;
}

#[tokio::test]
async fn evaluate_student_all_tracked_and_pass_mark_requires_published_grade() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-pm@x.edu", "Ada", "Owner", Role::Teacher).await;
        let student = user_actor(&pool, "s-pm@x.edu", "Bob", "Builder", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("PassMark Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        put_member(
            &mut tx,
            &owner,
            course.id,
            student.user_id(),
            CourseRole::Student,
        )
        .await
        .unwrap();
        publish_course(&mut tx, &owner, course.id).await.unwrap();

        let module = create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("M1").unwrap(),
            None,
        )
        .await
        .unwrap();
        publish_module(&mut tx, &owner, module.id, false)
            .await
            .unwrap();
        let a1 = create_assignment(
            &mut tx,
            &owner,
            module.id,
            "Exam",
            "100",
            Some(CompletionPolicyInput {
                kind: CompletionPolicyKind::Graded,
                points: None,
            }),
            true,
        )
        .await;

        // Setting AllTrackedAndPassMark before pass_mark is configured fails with InvalidMode.
        let missing_pm = update_completion_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            CompletionMode::AllTrackedAndPassMark,
        )
        .await
        .unwrap_err();
        assert!(matches!(
            missing_pm,
            ProgressError::InvalidMode { field: "mode", .. }
        ));

        update_settings(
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

        // Twelve scale refuses AllTrackedAndPassMark even when pass_mark row exists.
        let twelve_err = update_completion_settings(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            course.id,
            CompletionMode::AllTrackedAndPassMark,
        )
        .await
        .unwrap_err();
        assert!(matches!(
            twelve_err,
            ProgressError::InvalidMode { field: "mode", .. }
        ));

        update_completion_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            CompletionMode::AllTrackedAndPassMark,
        )
        .await
        .unwrap();

        // Save draft score 90 (unpublished) and publish 50 (below pass_mark 60).
        save_grade(
            &mut tx,
            &owner,
            a1,
            student.user_id(),
            GradeInput {
                score: Some("50".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        publish_grades(
            &mut tx,
            &owner,
            a1,
            Students::Listed(vec![student.user_id()]),
        )
        .await
        .unwrap();
        save_grade(
            &mut tx,
            &owner,
            a1,
            student.user_id(),
            GradeInput {
                score: Some("90".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        lock_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: a1,
                student_id: student.user_id(),
            },
        )
        .await
        .unwrap();
        replace_source_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: a1,
                student_id: student.user_id(),
            },
            &[SourceFact {
                item_id: a1,
                student_id: student.user_id(),
                submitted_at: None,
                published_score: Some(dec("50")),
            }],
        )
        .await
        .unwrap();
        evaluate_item_completion(&mut tx, a1, student.user_id())
            .await
            .unwrap();
        evaluate_student(&mut tx, GradingScale::Hundred, course.id, student.user_id())
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let mut conn = pool.acquire().await.unwrap();
        let my = my_progress(&mut conn, &student, GradingScale::Hundred, course.id)
            .await
            .unwrap();
        assert_eq!(my.completed_count, 1);
        assert_eq!(my.total_count, 1);
        assert!(!my.course_completed);
        assert_eq!(my.pass_mark, Some(dec("60")));
        assert_eq!(my.current_total, Some(dec("50")));
        assert_eq!(my.pass_mark_met, Some(false));
        assert_eq!(outbox_count(&pool, "course.completed").await, 0);

        // Publish draft 90 -> now meets pass mark.
        let mut tx = pool.begin().await.unwrap();
        publish_grades(
            &mut tx,
            &owner,
            a1,
            Students::Listed(vec![student.user_id()]),
        )
        .await
        .unwrap();
        lock_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: a1,
                student_id: student.user_id(),
            },
        )
        .await
        .unwrap();
        replace_source_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: a1,
                student_id: student.user_id(),
            },
            &[SourceFact {
                item_id: a1,
                student_id: student.user_id(),
                submitted_at: None,
                published_score: Some(dec("90")),
            }],
        )
        .await
        .unwrap();
        evaluate_item_completion(&mut tx, a1, student.user_id())
            .await
            .unwrap();
        evaluate_student(&mut tx, GradingScale::Hundred, course.id, student.user_id())
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let my_after = my_progress(&mut conn, &student, GradingScale::Hundred, course.id)
            .await
            .unwrap();
        assert!(my_after.course_completed);
        assert!(my_after.completed_at.is_some());
        assert_eq!(my_after.current_total, Some(dec("90")));
        assert_eq!(my_after.pass_mark_met, Some(true));
        assert_eq!(outbox_count(&pool, "course.completed").await, 1);
    })
    .await;
}

#[tokio::test]
async fn recheck_and_rebuild_handle_visibility_archive_and_event_suppression() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-rec@x.edu", "Ada", "Owner", Role::Teacher).await;
        let student = user_actor(&pool, "s-rec@x.edu", "Lin", "Student", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Recheck Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        put_member(
            &mut tx,
            &owner,
            course.id,
            student.user_id(),
            CourseRole::Student,
        )
        .await
        .unwrap();
        let module = create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("M1").unwrap(),
            None,
        )
        .await
        .unwrap();
        publish_module(&mut tx, &owner, module.id, false)
            .await
            .unwrap();
        let assign = create_assignment(
            &mut tx,
            &owner,
            module.id,
            "HW1",
            "20",
            Some(CompletionPolicyInput {
                kind: CompletionPolicyKind::Submitted,
                points: None,
            }),
            false,
        )
        .await;
        // Record submitted fact while course & item are still draft -> no events yet.
        lock_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: assign,
                student_id: student.user_id(),
            },
        )
        .await
        .unwrap();
        replace_source_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: assign,
                student_id: student.user_id(),
            },
            &[SourceFact {
                item_id: assign,
                student_id: student.user_id(),
                submitted_at: Some(Utc::now()),
                published_score: None,
            }],
        )
        .await
        .unwrap();
        evaluate_item_completion(&mut tx, assign, student.user_id())
            .await
            .unwrap();
        recheck_course(&mut tx, GradingScale::Hundred, course.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(outbox_count(&pool, "activity.completed").await, 0);
        assert_eq!(outbox_count(&pool, "course.completed").await, 0);

        // Publish both item and course, then run recheck_course -> emits both events once.
        let mut tx = pool.begin().await.unwrap();
        publish_item(&mut tx, &owner, assign).await.unwrap();
        publish_course(&mut tx, &owner, course.id).await.unwrap();
        recheck_course(&mut tx, GradingScale::Hundred, course.id)
            .await
            .unwrap();
        recheck_course(&mut tx, GradingScale::Hundred, course.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(outbox_count(&pool, "activity.completed").await, 1);
        assert_eq!(outbox_count(&pool, "course.completed").await, 1);

        // Create a second course, archive it, and add a completed item while draft -> rebuild_course
        // populates progress.course_completions silently without emitting any new events.
        let mut tx = pool.begin().await.unwrap();
        let archived = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Archived Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        put_member(
            &mut tx,
            &owner,
            archived.id,
            student.user_id(),
            CourseRole::Student,
        )
        .await
        .unwrap();
        let m2 = create_module(
            &mut tx,
            &owner,
            archived.id,
            ContentTitle::parse("M2").unwrap(),
            None,
        )
        .await
        .unwrap();
        publish_module(&mut tx, &owner, m2.id, false).await.unwrap();
        let a2 = create_assignment(
            &mut tx,
            &owner,
            m2.id,
            "HW2",
            "10",
            Some(CompletionPolicyInput {
                kind: CompletionPolicyKind::Submitted,
                points: None,
            }),
            true,
        )
        .await;
        lock_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: a2,
                student_id: student.user_id(),
            },
        )
        .await
        .unwrap();
        replace_source_facts(
            &mut tx,
            &FactScope::Pair {
                item_id: a2,
                student_id: student.user_id(),
            },
            &[SourceFact {
                item_id: a2,
                student_id: student.user_id(),
                submitted_at: Some(Utc::now()),
                published_score: None,
            }],
        )
        .await
        .unwrap();
        evaluate_item_completion(&mut tx, a2, student.user_id())
            .await
            .unwrap();
        archive_course(&mut tx, &owner, archived.id).await.unwrap();
        // recheck_course skips archived courses.
        recheck_course(&mut tx, GradingScale::Hundred, archived.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(
            completion_row(&pool, archived.id, student.user_id())
                .await
                .is_none()
        );

        // rebuild_course evaluates archived regular courses silently (sets completed_at +
        // completed_announced_at, zero events emitted).
        let mut tx = pool.begin().await.unwrap();
        rebuild_course(&mut tx, GradingScale::Hundred, Some(archived.id))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let (arch_comp, arch_ann) = completion_row(&pool, archived.id, student.user_id())
            .await
            .unwrap();
        assert!(arch_comp.is_some());
        assert!(arch_ann.is_some());
        assert_eq!(outbox_count(&pool, "activity.completed").await, 1);
        assert_eq!(outbox_count(&pool, "course.completed").await, 1);

        // Removing student from course and running recheck_course clears completed_at while
        // keeping completed_announced_at.
        let mut tx = pool.begin().await.unwrap();
        remove_member(&mut tx, &owner, course.id, student.user_id())
            .await
            .unwrap();
        recheck_course(&mut tx, GradingScale::Hundred, course.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let (removed_comp, removed_ann) = completion_row(&pool, course.id, student.user_id())
            .await
            .unwrap();
        assert!(removed_comp.is_none());
        assert!(removed_ann.is_some());
    })
    .await;
}

#[tokio::test]
async fn matrix_filters_off_mode_audit_copy_and_purge_behave_as_specified() {
    db_test(async |pool| {
        let admin = user_actor(&pool, "admin-m@x.edu", "Root", "Admin", Role::Admin).await;
        let owner = user_actor(&pool, "owner-m@x.edu", "Ada", "Owner", Role::Teacher).await;
        let s_done = user_actor(&pool, "alpha@x.edu", "Alice", "Adams", Role::Student).await;
        let s_prog = user_actor(&pool, "beta@x.edu", "Bob", "Brown", Role::Student).await;
        let s_none = user_actor(&pool, "gamma@x.edu", "Cara", "Clark", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Matrix Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        for s in [&s_done, &s_prog, &s_none] {
            put_member(&mut tx, &owner, course.id, s.user_id(), CourseRole::Student)
                .await
                .unwrap();
        }
        publish_course(&mut tx, &owner, course.id).await.unwrap();
        let m1 = create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("M1").unwrap(),
            None,
        )
        .await
        .unwrap();
        publish_module(&mut tx, &owner, m1.id, false).await.unwrap();
        let i1 = create_lecture(&mut tx, &owner, m1.id, "Item 1", None, true).await;
        let i2 = create_lecture(&mut tx, &owner, m1.id, "Item 2", None, true).await;

        mark_done(&mut tx, &s_done, i1).await.unwrap();
        mark_done(&mut tx, &s_done, i2).await.unwrap();
        evaluate_student(&mut tx, GradingScale::Hundred, course.id, s_done.user_id())
            .await
            .unwrap();
        mark_done(&mut tx, &s_prog, i1).await.unwrap();
        evaluate_student(&mut tx, GradingScale::Hundred, course.id, s_prog.user_id())
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let recheck_before = outbox_count(&pool, "course.progress_recheck").await;

        // Admin updates settings -> audit_implicit writes course.completion_settings + emits recheck.
        let mut tx = pool.begin().await.unwrap();
        update_completion_settings(
            &mut tx,
            &admin,
            GradingScale::Hundred,
            course.id,
            CompletionMode::AllTracked,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let audit_count = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM events.audit_entries
               WHERE action = 'course.completion_settings' AND resource_id = $1"#,
            course.id
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audit_count, 1);
        assert_eq!(
            outbox_count(&pool, "course.progress_recheck").await,
            recheck_before + 1
        );

        let mut conn = pool.acquire().await.unwrap();
        // Default sorted by surname, name: Adams, Brown, Clark.
        let full = course_progress(
            &mut conn,
            &owner,
            GradingScale::Hundred,
            course.id,
            CourseProgressFilter::default(),
        )
        .await
        .unwrap();
        assert_eq!(full.mode, CompletionMode::AllTracked);
        assert_eq!(full.pass_mark, None);
        assert_eq!(full.items.len(), 2);
        let surnames: Vec<&str> = full.students.iter().map(|s| s.surname.as_str()).collect();
        assert_eq!(surnames, vec!["Adams", "Brown", "Clark"]);
        assert!(full.students[0].course_completed);
        assert!(full.students[0].completed_at.is_some());
        assert_eq!(full.students[0].current_total, None);
        assert_eq!(full.students[0].pass_mark_met, None);

        // Status filters
        let completed = course_progress(
            &mut conn,
            &owner,
            GradingScale::Hundred,
            course.id,
            CourseProgressFilter {
                q: None,
                status: ProgressFilterStatus::Completed,
            },
        )
        .await
        .unwrap();
        assert_eq!(completed.students.len(), 1);
        assert_eq!(completed.students[0].student_id, s_done.user_id());

        let in_prog = course_progress(
            &mut conn,
            &owner,
            GradingScale::Hundred,
            course.id,
            CourseProgressFilter {
                q: None,
                status: ProgressFilterStatus::InProgress,
            },
        )
        .await
        .unwrap();
        assert_eq!(in_prog.students.len(), 1);
        assert_eq!(in_prog.students[0].student_id, s_prog.user_id());

        let not_started = course_progress(
            &mut conn,
            &owner,
            GradingScale::Hundred,
            course.id,
            CourseProgressFilter {
                q: None,
                status: ProgressFilterStatus::NotStarted,
            },
        )
        .await
        .unwrap();
        assert_eq!(not_started.students.len(), 1);
        assert_eq!(not_started.students[0].student_id, s_none.user_id());

        // Email substring search `q` (including service-level trimming and blank handling).
        let by_email = course_progress(
            &mut conn,
            &owner,
            GradingScale::Hundred,
            course.id,
            CourseProgressFilter {
                q: Some("  BETA@  ".into()),
                status: ProgressFilterStatus::All,
            },
        )
        .await
        .unwrap();
        assert_eq!(by_email.students.len(), 1);
        assert_eq!(by_email.students[0].student_id, s_prog.user_id());

        let blank_q = course_progress(
            &mut conn,
            &owner,
            GradingScale::Hundred,
            course.id,
            CourseProgressFilter {
                q: Some("   ".into()),
                status: ProgressFilterStatus::All,
            },
        )
        .await
        .unwrap();
        assert_eq!(blank_q.students.len(), 3);

        // Student cannot call staff matrix; staff cannot call my_progress.
        assert!(matches!(
            course_progress(
                &mut conn,
                &s_done,
                GradingScale::Hundred,
                course.id,
                CourseProgressFilter::default()
            )
            .await,
            Err(ProgressError::Forbidden(AccessError::Denied))
        ));
        assert!(matches!(
            my_progress(&mut conn, &owner, GradingScale::Hundred, course.id).await,
            Err(ProgressError::Forbidden(AccessError::Denied))
        ));

        // Switch mode to Off and verify my_progress & course_progress + copy_settings + purge_course.
        let mut tx = pool.begin().await.unwrap();
        update_completion_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            CompletionMode::Off,
        )
        .await
        .unwrap();
        let tpl = new_template(&mut tx, &owner, course.id, None)
            .await
            .unwrap();
        copy_settings(&mut tx, course.id, tpl.id).await.unwrap();
        let from_tpl = new_course_from_template(&mut tx, &owner, tpl.id, None, None, None)
            .await
            .unwrap();
        copy_settings(&mut tx, tpl.id, from_tpl.id).await.unwrap();
        assert_eq!(
            course_mode(&mut tx, tpl.id).await.unwrap(),
            CompletionMode::Off
        );
        assert_eq!(
            course_mode(&mut tx, from_tpl.id).await.unwrap(),
            CompletionMode::Off
        );
        tx.commit().await.unwrap();

        let off_my = my_progress(&mut conn, &s_done, GradingScale::Hundred, course.id)
            .await
            .unwrap();
        assert_eq!(off_my.mode, CompletionMode::Off);
        assert_eq!(off_my.completed_count, 0);
        assert_eq!(off_my.total_count, 0);
        assert!(!off_my.course_completed);
        assert_eq!(off_my.completed_at, None);

        let off_matrix = course_progress(
            &mut conn,
            &owner,
            GradingScale::Hundred,
            course.id,
            CourseProgressFilter::default(),
        )
        .await
        .unwrap();
        assert_eq!(off_matrix.mode, CompletionMode::Off);
        assert_eq!(off_matrix.pass_mark, None);
        assert!(off_matrix.items.is_empty());
        assert_eq!(off_matrix.students.len(), 3);
        assert!(off_matrix.students.iter().all(|s| {
            s.completed_count == 0
                && s.total_count == 0
                && !s.course_completed
                && s.completed_at.is_none()
                && s.current_total.is_none()
                && s.pass_mark_met.is_none()
                && s.items.is_empty()
        }));

        // Archived course refuses update_completion_settings with Archived conflict.
        let mut tx = pool.begin().await.unwrap();
        archive_course(&mut tx, &owner, course.id).await.unwrap();
        let archived_err = update_completion_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            CompletionMode::AllTracked,
        )
        .await
        .unwrap_err();
        assert!(matches!(
            archived_err,
            ProgressError::Forbidden(AccessError::Archived)
        ));

        purge_course(&mut tx, course.id).await.unwrap();
        tx.commit().await.unwrap();
        assert!(
            completion_row(&pool, course.id, s_done.user_id())
                .await
                .is_none()
        );
        assert_eq!(
            course_mode(&mut pool.acquire().await.unwrap(), course.id)
                .await
                .unwrap(),
            CompletionMode::AllTracked
        );
    })
    .await;
}

#[test]
fn student_total_defaults_missing_scores_to_zero_only_when_pass_mark_exists() {
    let s1 = Uuid::now_v7();
    let s2 = Uuid::now_v7();
    let mut totals = HashMap::new();
    totals.insert(s1, dec("42.50"));

    assert_eq!(student_total(None, &totals, s1), None);
    assert_eq!(student_total(None, &totals, s2), None);
    assert_eq!(
        student_total(Some(dec("60")), &totals, s1),
        Some(dec("42.50"))
    );
    assert_eq!(
        student_total(Some(dec("60")), &totals, s2),
        Some(Decimal::ZERO)
    );
    assert_eq!(
        student_total(Some(Decimal::ZERO), &totals, s2),
        Some(Decimal::ZERO)
    );
}

#[test]
fn course_eval_context_evaluates_open_regular_off_and_pass_mark() {
    let s_pass = Uuid::now_v7();
    let s_fail = Uuid::now_v7();
    let ts = DateTime::UNIX_EPOCH;
    let mut totals = HashMap::new();
    totals.insert(s_pass, dec("75"));
    totals.insert(s_fail, dec("50"));
    let mut completion_map = HashMap::new();
    completion_map.insert(s_pass, ts);
    completion_map.insert(s_fail, ts);

    let open = CourseEvalContext {
        mode: CompletionMode::AllTrackedAndPassMark,
        open_regular_course: true,
        total_count: 2,
        pass_mark: Some(dec("60")),
        totals: totals.clone(),
        completion_map: completion_map.clone(),
    };
    let pass = open.evaluate(s_pass, 2);
    assert!(pass.course_completed);
    assert_eq!(pass.completed_at, Some(ts));
    assert_eq!(pass.current_total, Some(dec("75")));
    assert_eq!(pass.pass_mark_met, Some(true));

    let fail = open.evaluate(s_fail, 2);
    assert!(!fail.course_completed);
    assert_eq!(fail.completed_at, None);
    assert_eq!(fail.current_total, Some(dec("50")));
    assert_eq!(fail.pass_mark_met, Some(false));

    let draft = CourseEvalContext {
        open_regular_course: false,
        ..open
    };
    let draft_out = draft.evaluate(s_pass, 2);
    assert!(!draft_out.course_completed);
    assert_eq!(draft_out.completed_at, None);
}

#[test]
fn student_progress_summary_clamps_completed_count_to_total_count() {
    let s_inflated = Uuid::now_v7();
    let s_normal = Uuid::now_v7();
    let s_missing = Uuid::now_v7();
    let ts = DateTime::UNIX_EPOCH;

    let mut completion_map = HashMap::new();
    completion_map.insert(s_inflated, ts);

    let ctx = CourseEvalContext {
        mode: CompletionMode::AllTracked,
        open_regular_course: true,
        total_count: 2,
        pass_mark: None,
        totals: HashMap::new(),
        completion_map: completion_map.clone(),
    };

    let mut completed_counts = HashMap::new();
    completed_counts.insert(s_inflated, 3);
    completed_counts.insert(s_normal, 1);

    let inflated = student_progress_summary(&ctx, &completed_counts, s_inflated);
    assert_eq!(inflated.completed_count, 2);
    assert_eq!(inflated.total_count, 2);
    assert!(inflated.course_completed);
    assert_eq!(inflated.completed_at, Some(ts));

    let normal = student_progress_summary(&ctx, &completed_counts, s_normal);
    assert_eq!(normal.completed_count, 1);
    assert_eq!(normal.total_count, 2);
    assert!(!normal.course_completed);
    assert_eq!(normal.completed_at, None);

    let missing = student_progress_summary(&ctx, &completed_counts, s_missing);
    assert_eq!(missing.completed_count, 0);
    assert_eq!(missing.total_count, 2);
    assert!(!missing.course_completed);
    assert_eq!(missing.completed_at, None);

    let empty_ctx = CourseEvalContext {
        total_count: 0,
        completion_map,
        ..ctx
    };
    let zero_total = student_progress_summary(&empty_ctx, &completed_counts, s_inflated);
    assert_eq!(zero_total.completed_count, 0);
    assert_eq!(zero_total.total_count, 0);
    assert!(!zero_total.course_completed);
    assert_eq!(zero_total.completed_at, None);
}
