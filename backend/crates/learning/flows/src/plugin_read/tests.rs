use std::sync::LazyLock;

use access::{AccessError, Actor, Audience, CourseRole, PluginCaller, Scope};
use activity::{EffectiveProfiles, MaxPoints, types::no_submission};
use auth::{self, Email, NewUser, PersonName, UserStatus, UserUpdate};
use chrono::{TimeZone, Utc};
use common::Role;
use content::{
    self, Assignment, CompletionPolicyInput, CompletionPolicyKind, ContentTitle, ItemRules,
    NewItemInput, SubmissionSettings,
};
use gradebook::{GradeInput, SettingsPatch, Students, publish_grades, save_grade};
use progress::{self, CompletionMode};
use serde_json::Map;
use sqlx::PgPool;
use teaching::{self, CourseTitle};
use uuid::Uuid;
use vumlo_config::GradingScale;

use super::*;
use crate::tests::{create_item, db_test, kind};
use crate::{courses, items, people};

fn cursor() -> Cursor {
    Cursor {
        at: Utc.timestamp_micros(1_700_000_000_123_456).unwrap(),
        a: Uuid::now_v7(),
        b: Uuid::now_v7(),
    }
}

#[test]
fn a_cursor_reads_back_as_it_was_written_to_the_microsecond() {
    let cursor = cursor();
    let text = cursor.to_string();
    assert_eq!(text.parse::<Cursor>(), Ok(cursor));
    // Nothing a query string would have to escape.
    assert!(
        text.chars()
            .all(|c| c.is_ascii_hexdigit() || c == '-' || c == '.')
    );
}

#[test]
fn a_cursor_that_was_not_written_by_us_is_refused() {
    let good = cursor().to_string();
    for bad in [
        "",
        "junk",
        "1.2",
        "x.00000000-0000-0000-0000-000000000000.00000000-0000-0000-0000-000000000000",
        &format!("{good}.extra"),
        &good.replacen('.', "", 1),
    ] {
        assert!(bad.parse::<Cursor>().is_err(), "{bad}");
    }
}

#[test]
fn a_page_is_between_one_and_a_hundred_and_defaults_to_fifty() {
    assert_eq!(PluginPage::new(None, None).unwrap().limit, 50);
    assert_eq!(PluginPage::new(None, Some(0)).unwrap().limit, 1);
    assert_eq!(PluginPage::new(None, Some(10_000)).unwrap().limit, 100);
    assert!(PluginPage::new(Some("junk"), None).is_err());
    let good = cursor();
    assert_eq!(
        PluginPage::new(Some(&good.to_string()), Some(7))
            .unwrap()
            .after,
        Some(good)
    );
}

#[test]
fn the_extra_row_only_proves_there_is_more() {
    let key = |n: &u32| Cursor::by_id(Uuid::from_u128(u128::from(*n)));
    let more = PluginList::from_rows(vec![1, 2, 3], 2, key);
    assert_eq!(more.items, [1, 2]);
    assert_eq!(more.next, Some(Cursor::by_id(Uuid::from_u128(2))));
    let last = PluginList::from_rows(vec![1, 2], 2, key);
    assert_eq!(last.items, [1, 2]);
    assert_eq!(last.next, None);
}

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
            role,
        },
        hash,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    if role == Role::Admin {
        Actor::for_tests_in(user.id, role, Uuid::now_v7(), Audience::Console)
    } else {
        Actor::for_tests(user.id, role, Uuid::now_v7())
    }
}

#[tokio::test]
async fn course_progress_paginates_by_student_id_without_duplicates_or_omissions() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-page@x.edu", Role::Teacher).await;
        let mut students = Vec::new();
        for i in 0..5 {
            students.push(user_actor(&pool, &format!("s-page-{i}@x.edu"), Role::Student).await);
        }

        let mut tx = pool.begin().await.unwrap();
        let course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Paging").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        for s in &students {
            teaching::put_member(&mut tx, &owner, course.id, s.user_id(), CourseRole::Student)
                .await
                .unwrap();
        }
        courses::publish(&mut tx, &owner, course.id).await.unwrap();
        tx.commit().await.unwrap();

        let mut expected_ids: Vec<Uuid> = students.iter().map(Actor::user_id).collect();
        expected_ids.sort();

        let caller = PluginCaller::for_tests(&[Scope::ProgressRead]);
        let mut conn = pool.acquire().await.unwrap();

        let p1 = course_progress(
            &mut conn,
            &caller,
            course.id,
            PluginPage::new(None, Some(2)).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(p1.items.len(), 2);
        assert_eq!(
            p1.items.iter().map(|r| r.student_id).collect::<Vec<_>>(),
            expected_ids[0..2]
        );
        let c1 = p1.next.expect("first page has next cursor").to_string();

        let p2 = course_progress(
            &mut conn,
            &caller,
            course.id,
            PluginPage::new(Some(&c1), Some(2)).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(p2.items.len(), 2);
        assert_eq!(
            p2.items.iter().map(|r| r.student_id).collect::<Vec<_>>(),
            expected_ids[2..4]
        );
        let c2 = p2.next.expect("second page has next cursor").to_string();

        let p3 = course_progress(
            &mut conn,
            &caller,
            course.id,
            PluginPage::new(Some(&c2), Some(2)).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(p3.items.len(), 1);
        assert_eq!(p3.items[0].student_id, expected_ids[4]);
        assert_eq!(p3.next, None);

        // Exact boundary fetch (`limit == total students`) yields `next: None`.
        let exact = course_progress(
            &mut conn,
            &caller,
            course.id,
            PluginPage::new(None, Some(5)).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(
            exact.items.iter().map(|r| r.student_id).collect::<Vec<_>>(),
            expected_ids
        );
        assert_eq!(exact.next, None);

        // Resuming after the final student yields an empty page.
        let after_last = Cursor::by_id(expected_ids[4]).to_string();
        let empty = course_progress(
            &mut conn,
            &caller,
            course.id,
            PluginPage::new(Some(&after_last), Some(2)).unwrap(),
        )
        .await
        .unwrap();
        assert!(empty.items.is_empty());
        assert_eq!(empty.next, None);
    })
    .await;
}

#[tokio::test]
async fn course_progress_excludes_disabled_former_and_staff_members() {
    db_test(async |pool| {
        let admin = user_actor(&pool, "admin-excl@x.edu", Role::Admin).await;
        let owner = user_actor(&pool, "owner-excl@x.edu", Role::Teacher).await;
        let co_teacher = user_actor(&pool, "teacher-excl@x.edu", Role::Teacher).await;
        let assistant = user_actor(&pool, "assistant-excl@x.edu", Role::Teacher).await;
        let active_direct = user_actor(&pool, "active-direct@x.edu", Role::Student).await;
        let active_group = user_actor(&pool, "active-group@x.edu", Role::Student).await;
        let disabled_student = user_actor(&pool, "disabled@x.edu", Role::Student).await;
        let former_student = user_actor(&pool, "former@x.edu", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Exclusions").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        teaching::put_member(
            &mut tx,
            &owner,
            course.id,
            co_teacher.user_id(),
            CourseRole::Teacher,
        )
        .await
        .unwrap();
        teaching::put_member(
            &mut tx,
            &owner,
            course.id,
            assistant.user_id(),
            CourseRole::Assistant,
        )
        .await
        .unwrap();
        for s in [&active_direct, &disabled_student, &former_student] {
            teaching::put_member(&mut tx, &owner, course.id, s.user_id(), CourseRole::Student)
                .await
                .unwrap();
        }
        let group_id = org::seed_group(&mut tx, &admin, "Group A", &[active_group.user_id()])
            .await
            .unwrap();
        teaching::link_group(&mut tx, &owner, course.id, group_id, None)
            .await
            .unwrap();
        courses::publish(&mut tx, &owner, course.id).await.unwrap();

        // Drop `former_student` and disable `disabled_student`.
        teaching::remove_member(&mut tx, &owner, course.id, former_student.user_id())
            .await
            .unwrap();
        people::update_user(
            &mut tx,
            &admin,
            disabled_student.user_id(),
            UserUpdate {
                status: Some(UserStatus::Disabled),
                ..UserUpdate::default()
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let caller = PluginCaller::for_tests(&[Scope::ProgressRead]);
        let mut conn = pool.acquire().await.unwrap();
        let page = course_progress(
            &mut conn,
            &caller,
            course.id,
            PluginPage::new(None, None).unwrap(),
        )
        .await
        .unwrap();
        let mut returned: Vec<Uuid> = page.items.into_iter().map(|r| r.student_id).collect();
        returned.sort();
        let mut expected = vec![active_direct.user_id(), active_group.user_id()];
        expected.sort();
        assert_eq!(returned, expected);
    })
    .await;
}

#[tokio::test]
async fn course_progress_off_mode_returns_zeroed_progress_per_active_student() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-off@x.edu", Role::Teacher).await;
        let s1 = user_actor(&pool, "s1-off@x.edu", Role::Student).await;
        let s2 = user_actor(&pool, "s2-off@x.edu", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Off Mode").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        for s in [&s1, &s2] {
            teaching::put_member(&mut tx, &owner, course.id, s.user_id(), CourseRole::Student)
                .await
                .unwrap();
        }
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
        let lecture = create_item(
            &mut tx,
            &owner,
            rules(),
            module.id,
            ContentTitle::parse("Lecture 1").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        content::publish_item(&mut tx, &owner, lecture.id)
            .await
            .unwrap();
        courses::publish(&mut tx, &owner, course.id).await.unwrap();
        items::mark_done(&mut tx, &s1, GradingScale::Hundred, lecture.id)
            .await
            .unwrap();
        // Switch course completion mode to Off after s1 already completed the course.
        progress::update_completion_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            CompletionMode::Off,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let caller = PluginCaller::for_tests(&[Scope::ProgressRead]);
        let mut conn = pool.acquire().await.unwrap();
        let page = course_progress(
            &mut conn,
            &caller,
            course.id,
            PluginPage::new(None, None).unwrap(),
        )
        .await
        .unwrap();
        let mut expected_ids = vec![s1.user_id(), s2.user_id()];
        expected_ids.sort();
        assert_eq!(
            page.items.iter().map(|r| r.student_id).collect::<Vec<_>>(),
            expected_ids
        );
        assert!(page.items.iter().all(|r| {
            r.completed_count == 0
                && r.total_count == 0
                && !r.course_completed
                && r.completed_at.is_none()
        }));
    })
    .await;
}

#[tokio::test]
async fn course_progress_evaluates_all_tracked_pass_mark_and_draft_courses() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-eval@x.edu", Role::Teacher).await;
        let s_pass = user_actor(&pool, "s-pass@x.edu", Role::Student).await;
        let s_draft_grade = user_actor(&pool, "s-draft-grade@x.edu", Role::Student).await;
        let s_partial = user_actor(&pool, "s-partial@x.edu", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Pass Mark").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        for s in [&s_pass, &s_draft_grade, &s_partial] {
            teaching::put_member(&mut tx, &owner, course.id, s.user_id(), CourseRole::Student)
                .await
                .unwrap();
        }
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
        let lecture = create_item(
            &mut tx,
            &owner,
            rules(),
            module.id,
            ContentTitle::parse("Reading").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        content::publish_item(&mut tx, &owner, lecture.id)
            .await
            .unwrap();
        let exam = items::create_item(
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
                kind: CompletionPolicyKind::Graded,
                points: None,
            })),
        )
        .await
        .unwrap();
        content::publish_item(&mut tx, &owner, exam.id)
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

        // s_pass: completes lecture and gets published 70 (>= 60).
        items::mark_done(&mut tx, &s_pass, GradingScale::Hundred, lecture.id)
            .await
            .unwrap();
        save_grade(
            &mut tx,
            &owner,
            exam.id,
            s_pass.user_id(),
            GradeInput {
                score: Some("70".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        publish_grades(
            &mut tx,
            &owner,
            exam.id,
            Students::Listed(vec![s_pass.user_id()]),
        )
        .await
        .unwrap();

        // s_draft_grade: completes lecture, has published 50 (< 60), then saves draft 90 (unpublished).
        items::mark_done(&mut tx, &s_draft_grade, GradingScale::Hundred, lecture.id)
            .await
            .unwrap();
        save_grade(
            &mut tx,
            &owner,
            exam.id,
            s_draft_grade.user_id(),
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
            exam.id,
            Students::Listed(vec![s_draft_grade.user_id()]),
        )
        .await
        .unwrap();
        save_grade(
            &mut tx,
            &owner,
            exam.id,
            s_draft_grade.user_id(),
            GradeInput {
                score: Some("90".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();

        // s_partial: published 80 (>= 60), but has NOT marked lecture done.
        save_grade(
            &mut tx,
            &owner,
            exam.id,
            s_partial.user_id(),
            GradeInput {
                score: Some("80".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        publish_grades(
            &mut tx,
            &owner,
            exam.id,
            Students::Listed(vec![s_partial.user_id()]),
        )
        .await
        .unwrap();

        // Draft course with a published tracked item and completed fact stays incomplete.
        let draft_course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Still Draft").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        teaching::put_member(
            &mut tx,
            &owner,
            draft_course.id,
            s_pass.user_id(),
            CourseRole::Student,
        )
        .await
        .unwrap();
        let draft_mod = content::create_module(
            &mut tx,
            &owner,
            draft_course.id,
            ContentTitle::parse("Draft M").unwrap(),
            None,
        )
        .await
        .unwrap();
        content::publish_module(&mut tx, &owner, draft_mod.id, false)
            .await
            .unwrap();
        let draft_assign = items::create_item(
            &mut tx,
            &owner,
            rules(),
            draft_mod.id,
            NewItemInput::assignment(
                ContentTitle::parse("Draft Exam").unwrap(),
                None,
                Assignment {
                    assignment_type: kind(no_submission::ID),
                    config: Map::new(),
                    max_points: MaxPoints::parse("10").unwrap(),
                    is_bonus: false,
                    settings: SubmissionSettings::default(),
                    class_on: None,
                },
            )
            .with_completion_policy(Some(CompletionPolicyInput {
                kind: CompletionPolicyKind::Graded,
                points: None,
            })),
        )
        .await
        .unwrap();
        content::publish_item(&mut tx, &owner, draft_assign.id)
            .await
            .unwrap();
        save_grade(
            &mut tx,
            &owner,
            draft_assign.id,
            s_pass.user_id(),
            GradeInput {
                score: Some("10".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        publish_grades(&mut tx, &owner, draft_assign.id, Students::All)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let caller = PluginCaller::for_tests(&[Scope::ProgressRead]);
        let mut conn = pool.acquire().await.unwrap();
        let page = course_progress(
            &mut conn,
            &caller,
            course.id,
            PluginPage::new(None, None).unwrap(),
        )
        .await
        .unwrap();
        let by_id = |id: Uuid| {
            page.items
                .iter()
                .find(|r| r.student_id == id)
                .unwrap()
                .clone()
        };

        let pass_row = by_id(s_pass.user_id());
        assert_eq!(pass_row.completed_count, 2);
        assert_eq!(pass_row.total_count, 2);
        assert!(pass_row.course_completed);
        assert!(pass_row.completed_at.is_some());

        let draft_grade_row = by_id(s_draft_grade.user_id());
        assert_eq!(draft_grade_row.completed_count, 2);
        assert_eq!(draft_grade_row.total_count, 2);
        assert!(!draft_grade_row.course_completed);
        assert_eq!(draft_grade_row.completed_at, None);

        let partial_row = by_id(s_partial.user_id());
        assert_eq!(partial_row.completed_count, 1);
        assert_eq!(partial_row.total_count, 2);
        assert!(!partial_row.course_completed);
        assert_eq!(partial_row.completed_at, None);

        let draft_page = course_progress(
            &mut conn,
            &caller,
            draft_course.id,
            PluginPage::new(None, None).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(draft_page.items.len(), 1);
        assert_eq!(draft_page.items[0].completed_count, 1);
        assert_eq!(draft_page.items[0].total_count, 1);
        assert!(!draft_page.items[0].course_completed);
        assert_eq!(draft_page.items[0].completed_at, None);
    })
    .await;
}

#[tokio::test]
async fn course_progress_enforces_scope_course_grant_and_not_found_order() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-authz@x.edu", Role::Teacher).await;
        let mut tx = pool.begin().await.unwrap();
        let course_a = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Course A").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let course_b = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Course B").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let unknown = Uuid::now_v7();
        let page = PluginPage::new(None, None).unwrap();
        let mut conn = pool.acquire().await.unwrap();

        // Missing `progress:read`: 403 for both real and unknown courses.
        let wrong_scope = PluginCaller::for_tests(&[Scope::GradesRead, Scope::RosterRead]);
        assert!(matches!(
            course_progress(&mut conn, &wrong_scope, course_a.id, page).await,
            Err(PluginReadError::Forbidden(AccessError::Denied))
        ));
        assert!(matches!(
            course_progress(&mut conn, &wrong_scope, unknown, page).await,
            Err(PluginReadError::Forbidden(AccessError::Denied))
        ));

        // Granted only `course_a`: `course_b` and `unknown` both return 403 (ADR-0074).
        let scoped = PluginCaller::for_courses(&[Scope::ProgressRead], &[course_a.id]);
        assert!(
            course_progress(&mut conn, &scoped, course_a.id, page)
                .await
                .is_ok()
        );
        assert!(matches!(
            course_progress(&mut conn, &scoped, course_b.id, page).await,
            Err(PluginReadError::Forbidden(AccessError::Denied))
        ));
        assert!(matches!(
            course_progress(&mut conn, &scoped, unknown, page).await,
            Err(PluginReadError::Forbidden(AccessError::Denied))
        ));

        // Granted zero courses: 403 even on `course_a`.
        let none = PluginCaller::for_courses(&[Scope::ProgressRead], &[]);
        assert!(matches!(
            course_progress(&mut conn, &none, course_a.id, page).await,
            Err(PluginReadError::Forbidden(AccessError::Denied))
        ));

        // Granted all courses: unknown course returns 404.
        let all = PluginCaller::for_tests(&[Scope::ProgressRead]);
        assert!(matches!(
            course_progress(&mut conn, &all, unknown, page).await,
            Err(PluginReadError::NotFound)
        ));
    })
    .await;
}
