use std::sync::LazyLock;

use access::test_support::Role;
use access::{AccessError, Actor, Audience, CourseRole, PluginCaller, Scope};
use activity::{EffectiveProfiles, MaxPoints, types::no_submission};
use auth::{self, Email, NewUser, PersonName, UserStatus, UserUpdate};
use chrono::{TimeZone, Utc};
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
            kind: role.kind(),
            roles: auth::roles_for_tests(role),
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

#[tokio::test]
async fn course_final_grades_excludes_drafts_and_retracted_rows() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-fg@x.edu", Role::Teacher).await;
        let s_pub_score = user_actor(&pool, "fg-pub-score@x.edu", Role::Student).await;
        let s_pub_status = user_actor(&pool, "fg-pub-status@x.edu", Role::Student).await;
        let s_draft_only = user_actor(&pool, "fg-draft-only@x.edu", Role::Student).await;
        let s_retracted = user_actor(&pool, "fg-retracted@x.edu", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Final Grades Plugin").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        for s in [&s_pub_score, &s_pub_status, &s_draft_only, &s_retracted] {
            teaching::put_member(&mut tx, &owner, course.id, s.user_id(), CourseRole::Student)
                .await
                .unwrap();
        }
        courses::publish(&mut tx, &owner, course.id).await.unwrap();

        let period = final_grades::create_period(
            &mut tx,
            &owner,
            course.id,
            final_grades::CreatePeriodInput {
                title: "Semester 1".to_owned(),
                source: final_grades::PeriodSource::WholeCourse,
                module_ids: Vec::new(),
                source_period_ids: Vec::new(),
            },
        )
        .await
        .unwrap();

        final_grades::save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            period.id,
            s_pub_score.user_id(),
            final_grades::FinalGradeInput {
                score: Some("95".to_owned()),
                status: None,
                comment: Some("Strong work".to_owned()),
            },
        )
        .await
        .unwrap();
        final_grades::save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            period.id,
            s_pub_status.user_id(),
            final_grades::FinalGradeInput {
                score: None,
                status: Some(final_grades::FinalStatus::Exempt),
                comment: Some("Medical exemption".to_owned()),
            },
        )
        .await
        .unwrap();
        final_grades::save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            period.id,
            s_retracted.user_id(),
            final_grades::FinalGradeInput {
                score: Some("77".to_owned()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();
        final_grades::publish_final_grades(&mut tx, &owner, course.id, period.id, None)
            .await
            .unwrap();

        // Save an unpublished edit for `s_pub_score`, a draft-only row for `s_draft_only`,
        // and retract `s_retracted`.
        final_grades::save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            period.id,
            s_pub_score.user_id(),
            final_grades::FinalGradeInput {
                score: Some("42".to_owned()),
                status: None,
                comment: Some("Unpublished edit".to_owned()),
            },
        )
        .await
        .unwrap();
        final_grades::save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            period.id,
            s_draft_only.user_id(),
            final_grades::FinalGradeInput {
                score: Some("88".to_owned()),
                status: None,
                comment: Some("Draft only".to_owned()),
            },
        )
        .await
        .unwrap();
        final_grades::save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            period.id,
            s_retracted.user_id(),
            final_grades::FinalGradeInput::default(),
        )
        .await
        .unwrap();
        final_grades::publish_final_grades(
            &mut tx,
            &owner,
            course.id,
            period.id,
            Some(vec![s_retracted.user_id()]),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let caller = PluginCaller::for_tests(&[Scope::FinalGradesRead]);
        let mut conn = pool.acquire().await.unwrap();
        let page = course_final_grades(
            &mut conn,
            &caller,
            course.id,
            None,
            PluginPage::new(None, None).unwrap(),
        )
        .await
        .unwrap();

        assert_eq!(page.items.len(), 2);
        let score_row = page
            .items
            .iter()
            .find(|r| r.student_id == s_pub_score.user_id())
            .expect("published score row present");
        assert_eq!(score_row.period_id, period.id);
        assert_eq!(score_row.period_title, "Semester 1");
        assert_eq!(score_row.score.as_deref(), Some("95.00"));
        assert_eq!(score_row.status, None);
        assert_eq!(score_row.comment.as_deref(), Some("Strong work"));

        let status_row = page
            .items
            .iter()
            .find(|r| r.student_id == s_pub_status.user_id())
            .expect("published status row present");
        assert_eq!(status_row.period_id, period.id);
        assert_eq!(status_row.period_title, "Semester 1");
        assert_eq!(status_row.score, None);
        assert_eq!(status_row.status, Some(FinalStatus::Exempt));
        assert_eq!(status_row.comment.as_deref(), Some("Medical exemption"));

        assert!(page.items.iter().all(
            |r| r.student_id != s_draft_only.user_id() && r.student_id != s_retracted.user_id()
        ));
    })
    .await;
}

#[tokio::test]
async fn course_final_grades_filters_updated_since_and_paginates_across_periods() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-fg-page@x.edu", Role::Teacher).await;
        let s1 = user_actor(&pool, "fg-s1@x.edu", Role::Student).await;
        let s2 = user_actor(&pool, "fg-s2@x.edu", Role::Student).await;
        let s3 = user_actor(&pool, "fg-s3@x.edu", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Multi Period Paging").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        for s in [&s1, &s2, &s3] {
            teaching::put_member(&mut tx, &owner, course.id, s.user_id(), CourseRole::Student)
                .await
                .unwrap();
        }
        courses::publish(&mut tx, &owner, course.id).await.unwrap();

        let p1 = final_grades::create_period(
            &mut tx,
            &owner,
            course.id,
            final_grades::CreatePeriodInput {
                title: "Term 1".to_owned(),
                source: final_grades::PeriodSource::WholeCourse,
                module_ids: Vec::new(),
                source_period_ids: Vec::new(),
            },
        )
        .await
        .unwrap();
        let p2 = final_grades::create_period(
            &mut tx,
            &owner,
            course.id,
            final_grades::CreatePeriodInput {
                title: "Term 2".to_owned(),
                source: final_grades::PeriodSource::WholeCourse,
                module_ids: Vec::new(),
                source_period_ids: Vec::new(),
            },
        )
        .await
        .unwrap();

        // Batch 1 in one transaction: shares the exact same `published_at` across two periods and
        // two students, exercising the `(published_at, period_id, student_id)` tie-breaker.
        for (period_id, student_id, score) in [
            (p1.id, s1.user_id(), "81"),
            (p1.id, s2.user_id(), "82"),
            (p2.id, s1.user_id(), "83"),
        ] {
            final_grades::save_draft(
                &mut tx,
                &owner,
                GradingScale::Hundred,
                course.id,
                period_id,
                student_id,
                final_grades::FinalGradeInput {
                    score: Some(score.to_owned()),
                    status: None,
                    comment: None,
                },
            )
            .await
            .unwrap();
        }
        final_grades::publish_final_grades(&mut tx, &owner, course.id, p1.id, None)
            .await
            .unwrap();
        final_grades::publish_final_grades(&mut tx, &owner, course.id, p2.id, None)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        // Batch 2 in a separate transaction: strictly later `published_at`.
        let mut tx2 = pool.begin().await.unwrap();
        for (period_id, student_id, score) in [
            (p1.id, s3.user_id(), "91"),
            (p2.id, s2.user_id(), "92"),
            (p2.id, s3.user_id(), "93"),
        ] {
            final_grades::save_draft(
                &mut tx2,
                &owner,
                GradingScale::Hundred,
                course.id,
                period_id,
                student_id,
                final_grades::FinalGradeInput {
                    score: Some(score.to_owned()),
                    status: None,
                    comment: None,
                },
            )
            .await
            .unwrap();
        }
        final_grades::publish_final_grades(&mut tx2, &owner, course.id, p1.id, None)
            .await
            .unwrap();
        final_grades::publish_final_grades(&mut tx2, &owner, course.id, p2.id, None)
            .await
            .unwrap();
        tx2.commit().await.unwrap();

        let caller = PluginCaller::for_tests(&[Scope::FinalGradesRead]);
        let mut conn = pool.acquire().await.unwrap();

        // Page through all 6 rows with `limit = 2`.
        let mut collected = Vec::new();
        let mut cursor: Option<String> = None;
        for expected_pages in 0..3 {
            let page = course_final_grades(
                &mut conn,
                &caller,
                course.id,
                None,
                PluginPage::new(cursor.as_deref(), Some(2)).unwrap(),
            )
            .await
            .unwrap();
            assert_eq!(page.items.len(), 2);
            collected.extend(page.items);
            if expected_pages < 2 {
                cursor = Some(
                    page.next
                        .expect("non-final page has next_cursor")
                        .to_string(),
                );
            } else {
                assert_eq!(page.next, None);
            }
        }

        let keys: Vec<(chrono::DateTime<Utc>, Uuid, Uuid)> = collected
            .iter()
            .map(|r| (r.published_at, r.period_id, r.student_id))
            .collect();
        let mut sorted_keys = keys.clone();
        sorted_keys.sort();
        sorted_keys.dedup();
        assert_eq!(keys, sorted_keys);
        assert_eq!(keys.len(), 6);

        // Exact boundary fetch (`limit = 6`) returns `next: None`, and resuming after the last
        // item yields an empty page.
        let exact = course_final_grades(
            &mut conn,
            &caller,
            course.id,
            None,
            PluginPage::new(None, Some(6)).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(exact.items.len(), 6);
        assert_eq!(exact.next, None);

        let last = exact.items.last().unwrap();
        let after_last = Cursor {
            at: last.published_at,
            a: last.period_id,
            b: last.student_id,
        }
        .to_string();
        let empty = course_final_grades(
            &mut conn,
            &caller,
            course.id,
            None,
            PluginPage::new(Some(&after_last), Some(2)).unwrap(),
        )
        .await
        .unwrap();
        assert!(empty.items.is_empty());
        assert_eq!(empty.next, None);

        // `updated_since` is inclusive (`>=`) and excludes batch 1 when set to batch 2's time.
        let batch2_at = exact.items[3].published_at;
        assert!(batch2_at > exact.items[0].published_at);
        let since_batch2 = course_final_grades(
            &mut conn,
            &caller,
            course.id,
            Some(batch2_at),
            PluginPage::new(None, None).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(since_batch2.items.len(), 3);
        let mut since_pairs: Vec<(Uuid, Uuid)> = since_batch2
            .items
            .iter()
            .map(|r| (r.period_id, r.student_id))
            .collect();
        since_pairs.sort();
        let mut expected_batch2 = vec![
            (p1.id, s3.user_id()),
            (p2.id, s2.user_id()),
            (p2.id, s3.user_id()),
        ];
        expected_batch2.sort();
        assert_eq!(since_pairs, expected_batch2);

        let after_all = course_final_grades(
            &mut conn,
            &caller,
            course.id,
            Some(batch2_at + chrono::TimeDelta::microseconds(1)),
            PluginPage::new(None, None).unwrap(),
        )
        .await
        .unwrap();
        assert!(after_all.items.is_empty());
    })
    .await;
}

#[tokio::test]
async fn course_final_grades_enforces_scope_course_grant_and_not_found_order() {
    db_test(async |pool| {
        let owner = user_actor(&pool, "owner-fg-authz@x.edu", Role::Teacher).await;
        let mut tx = pool.begin().await.unwrap();
        let course_a = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("FG Course A").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let course_b = teaching::create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("FG Course B").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let unknown = Uuid::now_v7();
        let page = PluginPage::new(None, None).unwrap();
        let mut conn = pool.acquire().await.unwrap();

        // Missing `final_grades:read`: 403 for both real and unknown courses.
        let wrong_scope = PluginCaller::for_tests(&[Scope::GradesRead, Scope::ProgressRead]);
        assert!(matches!(
            course_final_grades(&mut conn, &wrong_scope, course_a.id, None, page).await,
            Err(PluginReadError::Forbidden(AccessError::Denied))
        ));
        assert!(matches!(
            course_final_grades(&mut conn, &wrong_scope, unknown, None, page).await,
            Err(PluginReadError::Forbidden(AccessError::Denied))
        ));

        // Granted only `course_a`: `course_b` and `unknown` both return 403.
        let scoped = PluginCaller::for_courses(&[Scope::FinalGradesRead], &[course_a.id]);
        assert!(
            course_final_grades(&mut conn, &scoped, course_a.id, None, page)
                .await
                .is_ok()
        );
        assert!(matches!(
            course_final_grades(&mut conn, &scoped, course_b.id, None, page).await,
            Err(PluginReadError::Forbidden(AccessError::Denied))
        ));
        assert!(matches!(
            course_final_grades(&mut conn, &scoped, unknown, None, page).await,
            Err(PluginReadError::Forbidden(AccessError::Denied))
        ));

        // Granted zero courses: 403 even on `course_a`.
        let none = PluginCaller::for_courses(&[Scope::FinalGradesRead], &[]);
        assert!(matches!(
            course_final_grades(&mut conn, &none, course_a.id, None, page).await,
            Err(PluginReadError::Forbidden(AccessError::Denied))
        ));

        // Granted all courses: unknown course returns 404.
        let all = PluginCaller::for_tests(&[Scope::FinalGradesRead]);
        assert!(matches!(
            course_final_grades(&mut conn, &all, unknown, None, page).await,
            Err(PluginReadError::NotFound)
        ));
    })
    .await;
}
