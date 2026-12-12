use std::collections::HashMap;

use chrono::NaiveDate;
use serde_json::{Map, Value};
use sqlx::types::Decimal;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use access::test_support::Role;
use access::{AccessError, Actor, Audience, CourseRole};
use activity::{EffectiveProfiles, MaxPoints, types::no_submission};
use auth::{self, Email, NewUser, PersonName};
use common::PageParams;
use content::{
    Assignment, ContentTitle, ItemRules, NewItemInput, begin_create_item, copy_course_content,
    create_module, finish_create_item, publish_item, publish_module,
};
use files::FileVerdict;
use gradebook::{GradeInput, SettingsPatch, Students, publish_grades, save_grade, update_settings};
use org::create_term;
use teaching::{
    CourseInfoUpdate, CourseTitle, archive_course, create_course, new_course_from_template,
    new_template, publish_course, put_member, remove_member, update_course_info,
};
use vumlo_config::{GradingScale, InstitutionMode};

use super::*;
use crate::model::{
    CreatePeriodInput, FinalGradeAction, FinalGradeInput, FinalStatus, PeriodPreset, PeriodSource,
    UpdatePeriodPatch,
};

async fn db_test(body: impl AsyncFnOnce(PgPool)) {
    events::testing::ensure_installed(events::Subscribers::new);
    activity::ensure_installed(|| activity::types::builtin_types().unwrap());
    test_support::db_test(body).await;
}

fn d(raw: &str) -> Decimal {
    raw.parse().expect("valid decimal")
}

async fn user_actor(
    pool: &PgPool,
    email: &str,
    name: &str,
    surname: &str,
    role: Role,
    audience: Audience,
) -> Actor {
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
    Actor::for_tests_in(user.id, role, Uuid::now_v7(), audience)
}

async fn create_assignment(
    conn: &mut PgConnection,
    owner: &Actor,
    module_id: Uuid,
    title: &str,
    max_points: &str,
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
            assignment_type: activity::get_graded(no_submission::ID).unwrap(),
            config: Map::new(),
            max_points: MaxPoints::parse(max_points).unwrap(),
            is_bonus: false,
            settings: Default::default(),
            class_on: None,
        },
    );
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

async fn outbox_events(pool: &PgPool, kind: &str) -> Vec<Value> {
    sqlx::query_scalar!(
        r#"SELECT payload FROM events.outbox WHERE type = $1 ORDER BY occurred_at, id"#,
        kind
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn audit_actions(pool: &PgPool, course_id: Uuid) -> Vec<String> {
    sqlx::query_scalar!(
        r#"SELECT action FROM events.audit_log WHERE resource_id = $1 ORDER BY at, id"#,
        course_id
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn school_year_and_single_final_presets_and_conflict_guards() {
    db_test(async |pool| {
        let owner = user_actor(
            &pool,
            "owner-pre@x.edu",
            "Ada",
            "Owner",
            Role::Teacher,
            Audience::App,
        )
        .await;
        let assistant = user_actor(
            &pool,
            "asst-pre@x.edu",
            "Bob",
            "Assist",
            Role::Student,
            Audience::App,
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let c1 = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("School Preset Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let c2 = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Single Final Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        put_member(
            &mut tx,
            &owner,
            c1.id,
            assistant.user_id(),
            CourseRole::Assistant,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        // Assistant cannot apply presets.
        let mut tx = pool.begin().await.unwrap();
        let denied = apply_preset(&mut tx, &assistant, c1.id, PeriodPreset::SchoolYear)
            .await
            .unwrap_err();
        assert!(matches!(
            denied,
            FinalGradesError::Forbidden(AccessError::Denied)
        ));

        // school_year creates Semester 1 (modules, empty), Semester 2 (modules, empty), Year (periods).
        let created = apply_preset(&mut tx, &owner, c1.id, PeriodPreset::SchoolYear)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        assert_eq!(created.len(), 3);
        assert_eq!(created[0].title, "Semester 1");
        assert_eq!(created[0].position, 0);
        assert_eq!(created[0].source, PeriodSource::Modules);
        assert!(created[0].module_ids.is_empty());
        assert!(created[0].source_period_ids.is_empty());

        assert_eq!(created[1].title, "Semester 2");
        assert_eq!(created[1].position, 1);
        assert_eq!(created[1].source, PeriodSource::Modules);
        assert!(created[1].module_ids.is_empty());
        assert!(created[1].source_period_ids.is_empty());

        assert_eq!(created[2].title, "Year");
        assert_eq!(created[2].position, 2);
        assert_eq!(created[2].source, PeriodSource::Periods);
        assert!(created[2].module_ids.is_empty());
        assert_eq!(
            created[2].source_period_ids,
            vec![created[0].id, created[1].id]
        );

        // Second preset call fails with PeriodsAlreadyExist (409).
        let mut tx = pool.begin().await.unwrap();
        let dup = apply_preset(&mut tx, &owner, c1.id, PeriodPreset::SingleFinal)
            .await
            .unwrap_err();
        assert!(matches!(dup, FinalGradesError::PeriodsAlreadyExist));

        // single_final creates Final (whole_course).
        let single = apply_preset(&mut tx, &owner, c2.id, PeriodPreset::SingleFinal)
            .await
            .unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].title, "Final");
        assert_eq!(single[0].position, 0);
        assert_eq!(single[0].source, PeriodSource::WholeCourse);

        // Archived course refuses mutations (AccessError::Archived -> 409).
        archive_course(&mut tx, &owner, c1.id).await.unwrap();
        let archived_err = create_period(
            &mut tx,
            &owner,
            c1.id,
            CreatePeriodInput {
                title: "Extra".into(),
                source: PeriodSource::WholeCourse,
                module_ids: vec![],
                source_period_ids: vec![],
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(
            archived_err,
            FinalGradesError::Forbidden(AccessError::Archived)
        ));
        tx.commit().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn period_crud_validates_depth_one_cross_course_submodules_and_reorder() {
    db_test(async |pool| {
        let owner = user_actor(
            &pool,
            "owner-crud@x.edu",
            "Ada",
            "Owner",
            Role::Teacher,
            Audience::App,
        )
        .await;
        let mut tx = pool.begin().await.unwrap();
        let course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Course A").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let other_course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Course B").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let top_mod = create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("Top 1").unwrap(),
            None,
        )
        .await
        .unwrap();
        let sub_mod = create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("Sub 1").unwrap(),
            Some(top_mod.id),
        )
        .await
        .unwrap();
        let other_mod = create_module(
            &mut tx,
            &owner,
            other_course.id,
            ContentTitle::parse("Other Top").unwrap(),
            None,
        )
        .await
        .unwrap();

        let other_period = create_period(
            &mut tx,
            &owner,
            other_course.id,
            CreatePeriodInput {
                title: "Other Final".into(),
                source: PeriodSource::WholeCourse,
                module_ids: vec![],
                source_period_ids: vec![],
            },
        )
        .await
        .unwrap();

        // Submodule and cross-course module rejected for Modules period.
        for bad_mod in [sub_mod.id, other_mod.id, Uuid::now_v7()] {
            let err = create_period(
                &mut tx,
                &owner,
                course.id,
                CreatePeriodInput {
                    title: "Bad Mod".into(),
                    source: PeriodSource::Modules,
                    module_ids: vec![bad_mod],
                    source_period_ids: vec![],
                },
            )
            .await
            .unwrap_err();
            assert!(matches!(err, FinalGradesError::Invalid(_)), "{bad_mod}");
        }

        let p_whole = create_period(
            &mut tx,
            &owner,
            course.id,
            CreatePeriodInput {
                title: "Term 1".into(),
                source: PeriodSource::WholeCourse,
                module_ids: vec![],
                source_period_ids: vec![],
            },
        )
        .await
        .unwrap();
        let p_mod = create_period(
            &mut tx,
            &owner,
            course.id,
            CreatePeriodInput {
                title: "Term 2".into(),
                source: PeriodSource::Modules,
                module_ids: vec![top_mod.id],
                source_period_ids: vec![],
            },
        )
        .await
        .unwrap();
        let p_rollup = create_period(
            &mut tx,
            &owner,
            course.id,
            CreatePeriodInput {
                title: "Year".into(),
                source: PeriodSource::Periods,
                module_ids: vec![],
                source_period_ids: vec![p_whole.id, p_mod.id],
            },
        )
        .await
        .unwrap();

        // Periods rollup refuses non-existent, cross-course, or Periods child (depth > 1).
        for bad_source in [Uuid::now_v7(), other_period.id, p_rollup.id] {
            let err = create_period(
                &mut tx,
                &owner,
                course.id,
                CreatePeriodInput {
                    title: "Bad Rollup".into(),
                    source: PeriodSource::Periods,
                    module_ids: vec![],
                    source_period_ids: vec![bad_source],
                },
            )
            .await
            .unwrap_err();
            assert!(matches!(err, FinalGradesError::Invalid(_)), "{bad_source}");
        }

        // PATCH refuses self-reference on p_rollup.
        let self_ref = update_period(
            &mut tx,
            &owner,
            course.id,
            p_rollup.id,
            UpdatePeriodPatch {
                source_period_ids: Some(vec![p_rollup.id]),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(self_ref, FinalGradesError::Invalid(_)));

        // PATCH refuses converting referenced child p_whole into Periods (409).
        let depth_err = update_period(
            &mut tx,
            &owner,
            course.id,
            p_whole.id,
            UpdatePeriodPatch {
                source: Some(PeriodSource::Periods),
                source_period_ids: Some(vec![p_mod.id]),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(
            depth_err,
            FinalGradesError::ReferencedPeriodCannotRollup
        ));

        // Reorder rejects incomplete or invalid lists, then succeeds with full list.
        let bad_reorder = reorder_periods(&mut tx, &owner, course.id, vec![p_whole.id, p_mod.id])
            .await
            .unwrap_err();
        assert!(matches!(bad_reorder, FinalGradesError::Invalid(_)));

        let reordered = reorder_periods(
            &mut tx,
            &owner,
            course.id,
            vec![p_rollup.id, p_mod.id, p_whole.id],
        )
        .await
        .unwrap();
        assert_eq!(
            reordered.iter().map(|p| p.id).collect::<Vec<_>>(),
            vec![p_rollup.id, p_mod.id, p_whole.id]
        );
        assert_eq!(
            reordered.iter().map(|p| p.position).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );

        // PATCH Modules -> WholeCourse clears module_ids.
        let updated = update_period(
            &mut tx,
            &owner,
            course.id,
            p_mod.id,
            UpdatePeriodPatch {
                title: Some("Term 2 Full".into()),
                source: Some(PeriodSource::WholeCourse),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(updated.title, "Term 2 Full");
        assert_eq!(updated.source, PeriodSource::WholeCourse);
        assert!(updated.module_ids.is_empty());

        tx.commit().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn delete_period_refuses_when_grades_or_rollup_references_exist() {
    db_test(async |pool| {
        let owner = user_actor(
            &pool,
            "owner-del@x.edu",
            "Ada",
            "Owner",
            Role::Teacher,
            Audience::App,
        )
        .await;
        let student = user_actor(
            &pool,
            "stu-del@x.edu",
            "Sam",
            "Student",
            Role::Student,
            Audience::App,
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Delete Guards").unwrap(),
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
        let periods = apply_preset(&mut tx, &owner, course.id, PeriodPreset::SchoolYear)
            .await
            .unwrap();
        let sem1 = periods[0].id;
        let sem2 = periods[1].id;
        let year = periods[2].id;

        // Referenced by Year rollup -> 409 PeriodIsReferenced.
        let ref_err = delete_period(&mut tx, &owner, course.id, sem1)
            .await
            .unwrap_err();
        assert!(matches!(ref_err, FinalGradesError::PeriodIsReferenced));

        // Save draft grade in Year -> 409 PeriodHasGrades.
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            course.id,
            year,
            student.user_id(),
            FinalGradeInput {
                score: Some("10".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();
        let grade_err = delete_period(&mut tx, &owner, course.id, year)
            .await
            .unwrap_err();
        assert!(matches!(grade_err, FinalGradesError::PeriodHasGrades));

        // Clear draft grade -> Year can be deleted, and then sem1 can be deleted.
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            course.id,
            year,
            student.user_id(),
            FinalGradeInput::default(),
        )
        .await
        .unwrap();
        delete_period(&mut tx, &owner, course.id, year)
            .await
            .unwrap();
        delete_period(&mut tx, &owner, course.id, sem1)
            .await
            .unwrap();

        let remaining = list_periods(&mut tx, &owner, course.id).await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, sem2);
        tx.commit().await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn board_suggestions_save_draft_apply_suggested_and_history() {
    db_test(async |pool| {
        let owner = user_actor(
            &pool,
            "owner-sug@x.edu",
            "Ada",
            "Owner",
            Role::Teacher,
            Audience::App,
        )
        .await;
        let s1 = user_actor(
            &pool,
            "s1-sug@x.edu",
            "Alice",
            "Adams",
            Role::Student,
            Audience::App,
        )
        .await;
        let s2 = user_actor(
            &pool,
            "s2-sug@x.edu",
            "Bob",
            "Brown",
            Role::Student,
            Audience::App,
        )
        .await;
        let s3 = user_actor(
            &pool,
            "s3-sug@x.edu",
            "Cara",
            "Clark",
            Role::Student,
            Audience::App,
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Suggestions Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        for s in [&s1, &s2, &s3] {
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
        let a1 = create_assignment(&mut tx, &owner, m1.id, "HW1", "12", true).await;
        let a2 = create_assignment(&mut tx, &owner, m1.id, "HW2", "12", true).await;

        // s1: a1 published = 9, a2 published = 10 -> suggested = 10 (raw 9.50).
        // Also save unpublished draft on a2 = 12 (must NOT affect suggestion, counts in unpublished_drafts).
        for (aid, score) in [(a1, "9"), (a2, "10")] {
            save_grade(
                &mut tx,
                &owner,
                aid,
                s1.user_id(),
                GradeInput {
                    score: Some(score.into()),
                    feedback: None,
                },
            )
            .await
            .unwrap();
            publish_grades(&mut tx, &owner, aid, Students::Listed(vec![s1.user_id()]))
                .await
                .unwrap();
        }
        save_grade(
            &mut tx,
            &owner,
            a2,
            s1.user_id(),
            GradeInput {
                score: Some("12".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();

        // s2: a1 published = 8, a2 draft-only = 12 -> suggested = 8 (raw 8.00), unpublished_drafts = 1.
        save_grade(
            &mut tx,
            &owner,
            a1,
            s2.user_id(),
            GradeInput {
                score: Some("8".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        publish_grades(&mut tx, &owner, a1, Students::Listed(vec![s2.user_id()]))
            .await
            .unwrap();
        save_grade(
            &mut tx,
            &owner,
            a2,
            s2.user_id(),
            GradeInput {
                score: Some("12".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        // s3 has no marks -> suggested = None.

        let period = create_period(
            &mut tx,
            &owner,
            course.id,
            CreatePeriodInput {
                title: "Sem 1".into(),
                source: PeriodSource::Modules,
                module_ids: vec![m1.id],
                source_period_ids: vec![],
            },
        )
        .await
        .unwrap();

        // Save manual draft for s2 (11 + comment) -> leaves published_* untouched.
        let s2_cell = save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            course.id,
            period.id,
            s2.user_id(),
            FinalGradeInput {
                score: Some("11".into()),
                status: None,
                comment: Some("Keep comment".into()),
            },
        )
        .await
        .unwrap();
        assert_eq!(s2_cell.draft_score, Some(d("11")));
        assert_eq!(s2_cell.draft_comment.as_deref(), Some("Keep comment"));
        assert_eq!(s2_cell.published_score, None);
        assert!(s2_cell.has_unpublished_changes);

        // Invalid score rejected on Twelve (0 and 9.5).
        for bad in ["0", "9.5"] {
            let err = save_draft(
                &mut tx,
                &owner,
                GradingScale::Twelve,
                course.id,
                period.id,
                s1.user_id(),
                FinalGradeInput {
                    score: Some(bad.into()),
                    status: None,
                    comment: None,
                },
            )
            .await
            .unwrap_err();
            assert!(matches!(err, FinalGradesError::Invalid(_)), "{bad}");
        }

        // apply_suggested with overwrite: false fills s1 (10), skips s2 (existing draft) and s3 (None).
        let applied_no_overwrite = apply_suggested(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            course.id,
            period.id,
            None,
            false,
        )
        .await
        .unwrap();
        assert_eq!(applied_no_overwrite.applied_count, 1);
        assert_eq!(applied_no_overwrite.skipped_count, 2);

        // apply_suggested with overwrite: true overwrites s2 draft score to 8 while keeping draft_comment.
        let applied_overwrite = apply_suggested(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            course.id,
            period.id,
            None,
            true,
        )
        .await
        .unwrap();
        assert_eq!(applied_overwrite.applied_count, 2);
        assert_eq!(applied_overwrite.skipped_count, 1);

        tx.commit().await.unwrap();

        let mut conn = pool.acquire().await.unwrap();
        let page1 = board(
            &mut conn,
            &owner,
            GradingScale::Twelve,
            course.id,
            PageParams::new(None, Some(2)).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(page1.target, None);
        assert_eq!(page1.pass_mark, None);
        assert_eq!(page1.rows.len(), 2);
        assert!(page1.next.is_some());

        let r_s1 = &page1.rows[0];
        assert_eq!(r_s1.user_id, s1.user_id());
        assert_eq!(r_s1.cells[0].draft_score, Some(d("10")));
        assert_eq!(r_s1.cells[0].published_score, None);
        assert_eq!(r_s1.cells[0].suggestion.suggested_score, Some(d("10")));
        assert_eq!(r_s1.cells[0].suggestion.raw_suggested, Some(d("9.50")));
        assert_eq!(r_s1.cells[0].suggestion.unpublished_drafts, 1);

        let r_s2 = &page1.rows[1];
        assert_eq!(r_s2.user_id, s2.user_id());
        assert_eq!(r_s2.cells[0].draft_score, Some(d("8")));
        assert_eq!(r_s2.cells[0].draft_comment.as_deref(), Some("Keep comment"));
        assert_eq!(r_s2.cells[0].suggestion.suggested_score, Some(d("8")));
        assert_eq!(r_s2.cells[0].suggestion.unpublished_drafts, 1);

        // History for s2 has save_draft then apply_suggested (newest first).
        let hist = grade_history(
            &mut conn,
            &owner,
            course.id,
            period.id,
            s2.user_id(),
            PageParams::new(None, Some(10)).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(hist.items.len(), 2);
        assert_eq!(hist.items[0].action, FinalGradeAction::ApplySuggested);
        assert_eq!(hist.items[0].score, Some(d("8")));
        assert_eq!(hist.items[0].comment.as_deref(), Some("Keep comment"));
        assert_eq!(hist.items[1].action, FinalGradeAction::SaveDraft);
        assert_eq!(hist.items[1].score, Some(d("11")));

        // Hundred scale respects custom course target in save_draft and board.
        let mut tx = pool.begin().await.unwrap();
        update_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            SettingsPatch {
                target: Some("120".into()),
                pass_mark: Some(Some("75".into())),
                layout: None,
            },
        )
        .await
        .unwrap();
        let over_target = save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            period.id,
            s3.user_id(),
            FinalGradeInput {
                score: Some("120.01".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(over_target, FinalGradesError::Invalid(_)));
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            period.id,
            s3.user_id(),
            FinalGradeInput {
                score: Some("115.50".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let hundred_board = board(
            &mut conn,
            &owner,
            GradingScale::Hundred,
            course.id,
            PageParams::new(None, Some(10)).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(hundred_board.target, Some(d("120.00")));
        assert_eq!(hundred_board.pass_mark, Some(d("75.00")));
    })
    .await;
}

#[tokio::test]
async fn publish_emits_only_non_empty_skips_former_and_audits_admin() {
    db_test(async |pool| {
        let admin = user_actor(
            &pool,
            "admin-pub@x.edu",
            "Root",
            "Admin",
            Role::Admin,
            Audience::App,
        )
        .await;
        let owner = user_actor(
            &pool,
            "owner-pub@x.edu",
            "Ada",
            "Owner",
            Role::Teacher,
            Audience::App,
        )
        .await;
        let active = user_actor(
            &pool,
            "active-pub@x.edu",
            "Alice",
            "Active",
            Role::Student,
            Audience::App,
        )
        .await;
        let leaving = user_actor(
            &pool,
            "leave-pub@x.edu",
            "Bob",
            "Leaving",
            Role::Student,
            Audience::App,
        )
        .await;
        let assistant = user_actor(
            &pool,
            "asst-pub@x.edu",
            "Carl",
            "Assist",
            Role::Student,
            Audience::App,
        )
        .await;
        let stranger = user_actor(
            &pool,
            "stranger-pub@x.edu",
            "Eve",
            "Stranger",
            Role::Student,
            Audience::App,
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Publish Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        for s in [&active, &leaving] {
            put_member(&mut tx, &owner, course.id, s.user_id(), CourseRole::Student)
                .await
                .unwrap();
        }
        put_member(
            &mut tx,
            &owner,
            course.id,
            assistant.user_id(),
            CourseRole::Assistant,
        )
        .await
        .unwrap();
        publish_course(&mut tx, &owner, course.id).await.unwrap();

        let periods = apply_preset(&mut tx, &owner, course.id, PeriodPreset::SchoolYear)
            .await
            .unwrap();
        let sem1 = periods[0].id;
        let sem2 = periods[1].id;
        let year = periods[2].id;

        // Save draft for both active and leaving, then remove leaving from roster.
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            course.id,
            sem1,
            active.user_id(),
            FinalGradeInput {
                score: Some("10".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            course.id,
            sem1,
            leaving.user_id(),
            FinalGradeInput {
                score: Some("9".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();
        remove_member(&mut tx, &owner, course.id, leaving.user_id())
            .await
            .unwrap();

        // Former student write returns StudentFormer (409); stranger returns StudentNotFound (404).
        let former_err = save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            course.id,
            sem1,
            leaving.user_id(),
            FinalGradeInput {
                score: Some("11".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(former_err, FinalGradesError::StudentFormer));

        let stranger_err = save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            course.id,
            sem1,
            stranger.user_id(),
            FinalGradeInput {
                score: Some("11".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(stranger_err, FinalGradesError::StudentNotFound));

        // Assistant cannot publish.
        let asst_err = publish_final_grades(&mut tx, &assistant, course.id, sem1, None)
            .await
            .unwrap_err();
        assert!(matches!(
            asst_err,
            FinalGradesError::Forbidden(AccessError::Denied)
        ));

        // Admin publishes all -> skips former `leaving`, publishes `active` only, writes audit log!
        let published = publish_final_grades(&mut tx, &admin, course.id, sem1, None)
            .await
            .unwrap();
        assert_eq!(published, vec![active.user_id()]);

        // Also save & publish Exempt for active on sem2 -> Year rollup suggests 10!
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            course.id,
            sem2,
            active.user_id(),
            FinalGradeInput {
                score: None,
                status: Some(FinalStatus::Exempt),
                comment: None,
            },
        )
        .await
        .unwrap();
        publish_final_grades(&mut tx, &owner, course.id, sem2, None)
            .await
            .unwrap();

        tx.commit().await.unwrap();

        let events = outbox_events(&pool, "final_grade.published").await;
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["course_id"], serde_json::json!(course.id));
        assert_eq!(events[0]["period_id"], serde_json::json!(sem1));
        assert_eq!(events[0]["student_id"], serde_json::json!(active.user_id()));

        let audits = audit_actions(&pool, course.id).await;
        assert!(audits.contains(&"final_grades.publish".to_owned()));

        // Board shows Year suggestion = 10 for active, and `former: true` for leaving.
        let mut conn = pool.acquire().await.unwrap();
        let b = board(
            &mut conn,
            &assistant,
            GradingScale::Twelve,
            course.id,
            PageParams::new(None, Some(10)).unwrap(),
        )
        .await
        .unwrap();
        let active_row = b
            .rows
            .iter()
            .find(|r| r.user_id == active.user_id())
            .unwrap();
        assert!(!active_row.former);
        let year_cell = active_row
            .cells
            .iter()
            .find(|c| c.period_id == year)
            .unwrap();
        assert_eq!(year_cell.suggestion.suggested_score, Some(d("10")));
        assert_eq!(year_cell.suggestion.missing_sources, 0);

        let former_row = b
            .rows
            .iter()
            .find(|r| r.user_id == leaving.user_id())
            .unwrap();
        assert!(former_row.former);

        // Retract active's grade on sem1 -> publishes retraction, writes history, emits NO event!
        let mut tx = pool.begin().await.unwrap();
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            course.id,
            sem1,
            active.user_id(),
            FinalGradeInput::default(),
        )
        .await
        .unwrap();
        let retracted = publish_final_grades(&mut tx, &owner, course.id, sem1, None)
            .await
            .unwrap();
        assert_eq!(retracted, vec![active.user_id()]);
        tx.commit().await.unwrap();

        assert_eq!(outbox_events(&pool, "final_grade.published").await.len(), 2);
        let hist = grade_history(
            &mut conn,
            &owner,
            course.id,
            sem1,
            active.user_id(),
            PageParams::new(None, Some(10)).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(hist.items[0].action, FinalGradeAction::Publish);
        assert_eq!(hist.items[0].score, None);
        assert_eq!(hist.items[0].status, None);
    })
    .await;
}

#[tokio::test]
async fn student_reads_never_expose_drafts_and_support_former_students() {
    db_test(async |pool| {
        let admin = user_actor(
            &pool,
            "admin-stu@x.edu",
            "Root",
            "Admin",
            Role::Admin,
            Audience::Console,
        )
        .await;
        let owner = user_actor(
            &pool,
            "owner-stu@x.edu",
            "Ada",
            "Owner",
            Role::Teacher,
            Audience::App,
        )
        .await;
        let s1 = user_actor(
            &pool,
            "s1-stu@x.edu",
            "Alice",
            "One",
            Role::Student,
            Audience::App,
        )
        .await;
        let former = user_actor(
            &pool,
            "former-stu@x.edu",
            "Bob",
            "Former",
            Role::Student,
            Audience::App,
        )
        .await;
        let stranger = user_actor(
            &pool,
            "stranger-stu@x.edu",
            "Eve",
            "Zero",
            Role::Student,
            Audience::App,
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let term = create_term(
            &mut tx,
            &admin,
            "Fall 2026",
            NaiveDate::from_ymd_opt(2026, 9, 1).unwrap(),
            NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(),
        )
        .await
        .unwrap();
        let open_course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Open Course").unwrap(),
            Some(term.id),
            None,
        )
        .await
        .unwrap();
        update_course_info(
            &mut tx,
            &owner,
            open_course.id,
            CourseInfoUpdate {
                code: Some("CS-101".into()),
                description: None,
            },
        )
        .await
        .unwrap();
        let draft_course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Draft Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();

        for cid in [open_course.id, draft_course.id] {
            for s in [&s1, &former] {
                put_member(&mut tx, &owner, cid, s.user_id(), CourseRole::Student)
                    .await
                    .unwrap();
            }
        }
        publish_course(&mut tx, &owner, open_course.id)
            .await
            .unwrap();

        let p_open = create_period(
            &mut tx,
            &owner,
            open_course.id,
            CreatePeriodInput {
                title: "Final".into(),
                source: PeriodSource::WholeCourse,
                module_ids: vec![],
                source_period_ids: vec![],
            },
        )
        .await
        .unwrap();
        let p_draft = create_period(
            &mut tx,
            &owner,
            draft_course.id,
            CreatePeriodInput {
                title: "Final".into(),
                source: PeriodSource::WholeCourse,
                module_ids: vec![],
                source_period_ids: vec![],
            },
        )
        .await
        .unwrap();

        // Save draft-only for s1 in open_course -> student MUST NOT see it yet.
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            open_course.id,
            p_open.id,
            s1.user_id(),
            FinalGradeInput {
                score: Some("7".into()),
                status: None,
                comment: Some("Secret draft".into()),
            },
        )
        .await
        .unwrap();

        // Save & publish for former, then update draft for former to 12, then remove former from roster.
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            open_course.id,
            p_open.id,
            former.user_id(),
            FinalGradeInput {
                score: Some("9".into()),
                status: None,
                comment: Some("Published comment".into()),
            },
        )
        .await
        .unwrap();
        publish_final_grades(
            &mut tx,
            &owner,
            open_course.id,
            p_open.id,
            Some(vec![former.user_id()]),
        )
        .await
        .unwrap();
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            open_course.id,
            p_open.id,
            former.user_id(),
            FinalGradeInput {
                score: Some("12".into()),
                status: None,
                comment: Some("Unpublished edit".into()),
            },
        )
        .await
        .unwrap();
        remove_member(&mut tx, &owner, open_course.id, former.user_id())
            .await
            .unwrap();

        // Draft course also has a published final grade (should stay hidden while course is draft).
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            draft_course.id,
            p_draft.id,
            s1.user_id(),
            FinalGradeInput {
                score: Some("10".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();
        publish_final_grades(&mut tx, &owner, draft_course.id, p_draft.id, None)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let mut conn = pool.acquire().await.unwrap();

        // Active student s1 with only draft in open_course sees empty periods, and draft_course is hidden (404).
        let s1_open = my_final_grades(&mut conn, &s1, GradingScale::Twelve, open_course.id)
            .await
            .unwrap();
        assert!(s1_open.periods.is_empty());
        assert!(matches!(
            my_final_grades(&mut conn, &s1, GradingScale::Twelve, draft_course.id)
                .await
                .unwrap_err(),
            FinalGradesError::CourseNotFound
        ));
        assert!(
            me_final_grades(&mut conn, &s1, GradingScale::Twelve)
                .await
                .unwrap()
                .is_empty()
        );

        // Staff gets Forbidden(Denied); stranger gets CourseNotFound (404).
        assert!(matches!(
            my_final_grades(&mut conn, &owner, GradingScale::Twelve, open_course.id)
                .await
                .unwrap_err(),
            FinalGradesError::Forbidden(AccessError::Denied)
        ));
        assert!(matches!(
            my_final_grades(&mut conn, &stranger, GradingScale::Twelve, open_course.id)
                .await
                .unwrap_err(),
            FinalGradesError::CourseNotFound
        ));

        // Former student reads published value (9, "Published comment") — never draft (12)!
        let former_course =
            my_final_grades(&mut conn, &former, GradingScale::Twelve, open_course.id)
                .await
                .unwrap();
        assert_eq!(former_course.periods.len(), 1);
        assert_eq!(former_course.periods[0].score, Some(d("9")));
        assert_eq!(
            former_course.periods[0].comment.as_deref(),
            Some("Published comment")
        );

        let former_me = me_final_grades(&mut conn, &former, GradingScale::Twelve)
            .await
            .unwrap();
        assert_eq!(former_me.len(), 1);
        assert!(former_me[0].former);
        assert_eq!(former_me[0].course_id, open_course.id);
        assert_eq!(former_me[0].course_code, "CS-101");
        assert_eq!(former_me[0].term_name.as_deref(), Some("Fall 2026"));
        assert_eq!(former_me[0].periods[0].score, Some(d("9")));
    })
    .await;
}

#[tokio::test]
async fn lifecycle_init_copy_has_grades_purge_and_export() {
    db_test(async |pool| {
        let owner = user_actor(
            &pool,
            "owner-life@x.edu",
            "Ada",
            "Owner",
            Role::Teacher,
            Audience::App,
        )
        .await;
        let student = user_actor(
            &pool,
            "stu-life@x.edu",
            "Sam",
            "Life",
            Role::Student,
            Audience::App,
        )
        .await;

        let mut tx = pool.begin().await.unwrap();
        let uni_course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Uni Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        let school_course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("School Course").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();

        init_default_period(&mut tx, InstitutionMode::School, school_course.id)
            .await
            .unwrap();
        init_default_period(&mut tx, InstitutionMode::University, uni_course.id)
            .await
            .unwrap();
        // Idempotent second call.
        init_default_period(&mut tx, InstitutionMode::University, uni_course.id)
            .await
            .unwrap();

        assert!(
            list_periods(&mut tx, &owner, school_course.id)
                .await
                .unwrap()
                .is_empty()
        );
        let uni_periods = list_periods(&mut tx, &owner, uni_course.id).await.unwrap();
        assert_eq!(uni_periods.len(), 1);
        assert_eq!(uni_periods[0].title, "Final");
        assert_eq!(uni_periods[0].source, PeriodSource::WholeCourse);

        // Set up school_course with modules + school_year periods, copy to template, then to new course.
        let m1 = create_module(
            &mut tx,
            &owner,
            school_course.id,
            ContentTitle::parse("M1").unwrap(),
            None,
        )
        .await
        .unwrap();
        let m2 = create_module(
            &mut tx,
            &owner,
            school_course.id,
            ContentTitle::parse("M2").unwrap(),
            None,
        )
        .await
        .unwrap();
        let preset = apply_preset(&mut tx, &owner, school_course.id, PeriodPreset::SchoolYear)
            .await
            .unwrap();
        update_period(
            &mut tx,
            &owner,
            school_course.id,
            preset[0].id,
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
            school_course.id,
            preset[1].id,
            UpdatePeriodPatch {
                module_ids: Some(vec![m2.id]),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let template = new_template(&mut tx, &owner, school_course.id, None)
            .await
            .unwrap();
        let copied_to_tpl = copy_course_content(&mut tx, school_course.id, template.id)
            .await
            .unwrap();
        copy_periods(
            &mut tx,
            school_course.id,
            template.id,
            &copied_to_tpl.modules,
        )
        .await
        .unwrap();

        let tpl_periods = list_periods(&mut tx, &owner, template.id).await.unwrap();
        assert_eq!(tpl_periods.len(), 3);
        let tpl_mod_map: HashMap<Uuid, Uuid> = copied_to_tpl.modules.into_iter().collect();
        assert_eq!(tpl_periods[0].module_ids, vec![tpl_mod_map[&m1.id]]);
        assert_eq!(tpl_periods[1].module_ids, vec![tpl_mod_map[&m2.id]]);
        assert_eq!(
            tpl_periods[2].source_period_ids,
            vec![tpl_periods[0].id, tpl_periods[1].id]
        );
        assert_ne!(tpl_periods[0].id, preset[0].id);

        // Export & purge checks.
        put_member(
            &mut tx,
            &owner,
            school_course.id,
            student.user_id(),
            CourseRole::Student,
        )
        .await
        .unwrap();
        save_draft(
            &mut tx,
            &owner,
            GradingScale::Twelve,
            school_course.id,
            preset[0].id,
            student.user_id(),
            FinalGradeInput {
                score: Some("10".into()),
                status: None,
                comment: None,
            },
        )
        .await
        .unwrap();
        assert!(
            has_final_grades_in_course(&mut tx, school_course.id)
                .await
                .unwrap()
        );
        assert!(purge_course(&mut tx, school_course.id).await.is_err());

        // Draft only -> export grades map is empty; publish -> appears in export.
        let before_pub = published_for_export(&mut tx, school_course.id)
            .await
            .unwrap();
        assert_eq!(before_pub.periods.len(), 3);
        assert!(before_pub.grades.is_empty());

        publish_final_grades(&mut tx, &owner, school_course.id, preset[0].id, None)
            .await
            .unwrap();
        let after_pub = published_for_export(&mut tx, school_course.id)
            .await
            .unwrap();
        assert_eq!(
            after_pub.grades.get(&(student.user_id(), preset[0].id)),
            Some(&crate::PublishedFinalGrade {
                score: Some(d("10")),
                status: None,
            })
        );

        // Course with 0 grades (template) purges cleanly.
        let from_tpl = new_course_from_template(&mut tx, &owner, template.id, None, None, None)
            .await
            .unwrap();
        assert!(
            !has_final_grades_in_course(&mut tx, from_tpl.id)
                .await
                .unwrap()
        );
        assert!(
            !has_final_grades_in_course(&mut tx, template.id)
                .await
                .unwrap()
        );
        purge_course(&mut tx, template.id).await.unwrap();
        assert!(
            list_periods(&mut tx, &owner, template.id)
                .await
                .unwrap()
                .is_empty()
        );

        tx.commit().await.unwrap();
    })
    .await;
}
