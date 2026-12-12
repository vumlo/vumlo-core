use std::collections::HashMap;

use sqlx::PgPool;
use sqlx::types::Decimal;
use uuid::Uuid;

use super::*;
use access::test_support::Role;
use access::{Actor, CourseRole};
use activity::{EffectiveProfiles, MaxPoints, types::no_submission};
use auth::{self, Email, NewUser, PersonName};
use chrono::{Duration, Utc};
use content::{
    Assignment, ContentTitle, ItemRules, ModulePatch, NewItemInput, begin_create_item,
    create_module, finish_create_item, publish_item, publish_module, update_module,
};
use files::FileVerdict;
use serde_json::Map;
use teaching::{CourseTitle, create_course, publish_course, put_member};
use vumlo_config::GradingScale;

async fn db_test(body: impl AsyncFnOnce(PgPool)) {
    events::testing::ensure_installed(events::Subscribers::new);
    activity::ensure_installed(|| activity::types::builtin_types().unwrap());
    test_support::db_test(body).await;
}

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

async fn actor(pool: &PgPool, email: &str, role: Role) -> Actor {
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

async fn assignment(
    conn: &mut PgConnection,
    owner: &Actor,
    module_id: Uuid,
    title: &str,
    max_points: &str,
    publish: bool,
) -> Uuid {
    assignment_with_bonus(conn, owner, module_id, title, max_points, false, publish).await
}

async fn assignment_with_bonus(
    conn: &mut PgConnection,
    owner: &Actor,
    module_id: Uuid,
    title: &str,
    max_points: &str,
    is_bonus: bool,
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
            is_bonus,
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

#[tokio::test]
async fn course_pass_mark_returns_none_on_twelve_and_reads_setting_on_hundred() {
    db_test(async |pool| {
        let owner = actor(&pool, "owner-pm@x.edu", Role::Teacher).await;
        let mut tx = pool.begin().await.unwrap();
        let course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("PassMark").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let mut conn = pool.acquire().await.unwrap();
        assert_eq!(
            crate::course_pass_mark(&mut conn, GradingScale::Hundred, course.id)
                .await
                .unwrap(),
            None
        );

        let mut tx = pool.begin().await.unwrap();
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
        tx.commit().await.unwrap();

        assert_eq!(
            crate::course_pass_mark(&mut conn, GradingScale::Twelve, course.id)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            crate::course_pass_mark(&mut conn, GradingScale::Hundred, course.id)
                .await
                .unwrap(),
            Some(d("60"))
        );
    })
    .await;
}

#[tokio::test]
async fn published_totals_ignores_draft_grades_and_returns_empty_on_twelve() {
    db_test(async |pool| {
        let owner = actor(&pool, "owner@x.edu", Role::Teacher).await;
        let s1 = actor(&pool, "s1@x.edu", Role::Student).await;
        let s2 = actor(&pool, "s2@x.edu", Role::Student).await;
        let s3 = actor(&pool, "s3@x.edu", Role::Student).await;
        let assistant = actor(&pool, "assistant@x.edu", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("Totals").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        put_member(
            &mut tx,
            &owner,
            course.id,
            s1.user_id(),
            CourseRole::Student,
        )
        .await
        .unwrap();
        put_member(
            &mut tx,
            &owner,
            course.id,
            s2.user_id(),
            CourseRole::Student,
        )
        .await
        .unwrap();
        put_member(
            &mut tx,
            &owner,
            course.id,
            s3.user_id(),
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

        let a1 = assignment(&mut tx, &owner, module.id, "A1", "40", true).await;
        let a2 = assignment(&mut tx, &owner, module.id, "A2", "60", true).await;
        // Draft item: even a published grade on a draft column must not enter student totals.
        let a_draft = assignment(&mut tx, &owner, module.id, "Draft", "50", false).await;

        // s1: a1 published = 35, a2 draft-only = 50, a_draft published = 30.
        save_grade(
            &mut tx,
            &owner,
            a1,
            s1.user_id(),
            GradeInput {
                score: Some("35".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        publish_grades(&mut tx, &owner, a1, Students::Listed(vec![s1.user_id()]))
            .await
            .unwrap();

        save_grade(
            &mut tx,
            &owner,
            a2,
            s1.user_id(),
            GradeInput {
                score: Some("50".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();

        save_grade(
            &mut tx,
            &owner,
            a_draft,
            s1.user_id(),
            GradeInput {
                score: Some("30".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        publish_grades(
            &mut tx,
            &owner,
            a_draft,
            Students::Listed(vec![s1.user_id()]),
        )
        .await
        .unwrap();

        // s2: draft-only = 40 on a1.
        save_grade(
            &mut tx,
            &owner,
            a1,
            s2.user_id(),
            GradeInput {
                score: Some("40".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let mut conn = pool.acquire().await.unwrap();

        // Twelve-point scale has no totals.
        assert_eq!(
            crate::published_totals(&mut conn, GradingScale::Twelve, course.id)
                .await
                .unwrap(),
            HashMap::new()
        );

        // Course with students and zero visible assignments returns 0 for each active student.
        let mut empty_tx = pool.begin().await.unwrap();
        let empty_course = create_course(
            &mut empty_tx,
            &owner,
            CourseTitle::parse("Empty").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        put_member(
            &mut empty_tx,
            &owner,
            empty_course.id,
            s1.user_id(),
            CourseRole::Student,
        )
        .await
        .unwrap();
        publish_course(&mut empty_tx, &owner, empty_course.id)
            .await
            .unwrap();
        empty_tx.commit().await.unwrap();
        assert_eq!(
            crate::published_totals(&mut conn, GradingScale::Hundred, empty_course.id)
                .await
                .unwrap(),
            HashMap::from([(s1.user_id(), Decimal::ZERO)])
        );

        let totals = crate::published_totals(&mut conn, GradingScale::Hundred, course.id)
            .await
            .unwrap();
        assert_eq!(totals.get(&s1.user_id()), Some(&d("35")));
        assert_eq!(totals.get(&s2.user_id()), Some(&d("0")));
        assert_eq!(totals.get(&s3.user_id()), Some(&d("0")));
        assert!(!totals.contains_key(&assistant.user_id()));

        let s1_summary = my_summary(&mut conn, &s1, GradingScale::Hundred, course.id)
            .await
            .unwrap()
            .unwrap();
        let s2_summary = my_summary(&mut conn, &s2, GradingScale::Hundred, course.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(totals[&s1.user_id()], s1_summary.outcome.total);
        assert_eq!(totals[&s2.user_id()], s2_summary.outcome.total);

        // Publish a2 = 50 for s1 and add a custom cap of 50 so totals follow layout rules 1:1.
        let mut tx = pool.begin().await.unwrap();
        publish_grades(&mut tx, &owner, a2, Students::Listed(vec![s1.user_id()]))
            .await
            .unwrap();
        update_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            SettingsPatch {
                target: None,
                pass_mark: Some(Some("50".into())),
                layout: Some(crate::layout::Layout::Custom),
            },
        )
        .await
        .unwrap();
        create_group(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            GroupInput {
                title: Some("Labs".into()),
                cap: Some("50".into()),
                best_k: None,
                counts: true,
                bonus: false,
            },
            vec![a1, a2],
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let capped = crate::published_totals(&mut conn, GradingScale::Hundred, course.id)
            .await
            .unwrap();
        let s1_capped = my_summary(&mut conn, &s1, GradingScale::Hundred, course.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(capped.get(&s1.user_id()), Some(&d("50")));
        assert_eq!(capped[&s1.user_id()], s1_capped.outcome.total);
    })
    .await;
}

#[tokio::test]
async fn course_target_returns_target_on_hundred_and_none_on_twelve() {
    db_test(async |pool| {
        let owner = actor(&pool, "owner-target@x.edu", Role::Teacher).await;
        let mut tx = pool.begin().await.unwrap();
        let course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("TargetCourse").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let mut conn = pool.acquire().await.unwrap();
        assert_eq!(
            crate::course_target(&mut conn, GradingScale::Hundred, course.id)
                .await
                .unwrap(),
            Some(d("100"))
        );
        assert_eq!(
            crate::course_target(&mut conn, GradingScale::Twelve, course.id)
                .await
                .unwrap(),
            None
        );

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
        tx.commit().await.unwrap();

        assert_eq!(
            crate::course_target(&mut conn, GradingScale::Hundred, course.id)
                .await
                .unwrap(),
            Some(d("120"))
        );
        assert_eq!(
            crate::course_target(&mut conn, GradingScale::Twelve, course.id)
                .await
                .unwrap(),
            None
        );
    })
    .await;
}

#[tokio::test]
async fn period_suggestion_inputs_excludes_drafts_and_matches_published_totals() {
    db_test(async |pool| {
        let owner = actor(&pool, "owner-psi@x.edu", Role::Teacher).await;
        let s1 = actor(&pool, "s1-psi@x.edu", Role::Student).await;
        let s2 = actor(&pool, "s2-psi@x.edu", Role::Student).await;
        let s3 = actor(&pool, "s3-psi@x.edu", Role::Student).await;
        let s4 = actor(&pool, "s4-psi@x.edu", Role::Student).await;

        let mut tx = pool.begin().await.unwrap();
        let course = create_course(
            &mut tx,
            &owner,
            CourseTitle::parse("SuggestionInputs").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        for student in [&s1, &s2, &s3, &s4] {
            put_member(
                &mut tx,
                &owner,
                course.id,
                student.user_id(),
                CourseRole::Student,
            )
            .await
            .unwrap();
        }
        publish_course(&mut tx, &owner, course.id).await.unwrap();

        let m1 = create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("Module 1").unwrap(),
            None,
        )
        .await
        .unwrap();
        publish_module(&mut tx, &owner, m1.id, false).await.unwrap();

        let sub1 = create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("Submodule 1").unwrap(),
            Some(m1.id),
        )
        .await
        .unwrap();
        publish_module(&mut tx, &owner, sub1.id, false)
            .await
            .unwrap();

        let m_draft = create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("Draft Module").unwrap(),
            None,
        )
        .await
        .unwrap();

        let m_future = create_module(
            &mut tx,
            &owner,
            course.id,
            ContentTitle::parse("Future Module").unwrap(),
            None,
        )
        .await
        .unwrap();
        publish_module(&mut tx, &owner, m_future.id, false)
            .await
            .unwrap();
        update_module(
            &mut tx,
            &owner,
            m_future.id,
            ModulePatch {
                publish_at: Some(Some(Utc::now() + Duration::days(1))),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let a1 = assignment(&mut tx, &owner, m1.id, "A1", "40", true).await;
        let a2 = assignment_with_bonus(&mut tx, &owner, sub1.id, "A2", "60", true, true).await;
        let a_draft = assignment(&mut tx, &owner, m1.id, "DraftItem", "50", false).await;
        let a_in_draft_mod =
            assignment(&mut tx, &owner, m_draft.id, "InDraftModule", "25", true).await;
        let a_in_future_mod =
            assignment(&mut tx, &owner, m_future.id, "InFutureModule", "30", true).await;

        // s1: a1 published = 35 (no pending draft), a2 draft-only = 50,
        // a_draft published + modified draft, a_in_draft_mod draft = 20,
        // a_in_future_mod draft = 15.
        save_grade(
            &mut tx,
            &owner,
            a1,
            s1.user_id(),
            GradeInput {
                score: Some("35".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        publish_grades(&mut tx, &owner, a1, Students::Listed(vec![s1.user_id()]))
            .await
            .unwrap();

        save_grade(
            &mut tx,
            &owner,
            a2,
            s1.user_id(),
            GradeInput {
                score: Some("50".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();

        save_grade(
            &mut tx,
            &owner,
            a_draft,
            s1.user_id(),
            GradeInput {
                score: Some("30".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        publish_grades(
            &mut tx,
            &owner,
            a_draft,
            Students::Listed(vec![s1.user_id()]),
        )
        .await
        .unwrap();
        save_grade(
            &mut tx,
            &owner,
            a_draft,
            s1.user_id(),
            GradeInput {
                score: Some("40".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();

        save_grade(
            &mut tx,
            &owner,
            a_in_draft_mod,
            s1.user_id(),
            GradeInput {
                score: Some("20".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        save_grade(
            &mut tx,
            &owner,
            a_in_future_mod,
            s1.user_id(),
            GradeInput {
                score: Some("15".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();

        // s2: a1 published = 40 then draft changed to 25; a2 draft feedback-only.
        save_grade(
            &mut tx,
            &owner,
            a1,
            s2.user_id(),
            GradeInput {
                score: Some("40".into()),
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
            a1,
            s2.user_id(),
            GradeInput {
                score: Some("25".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();

        save_grade(
            &mut tx,
            &owner,
            a2,
            s2.user_id(),
            GradeInput {
                score: None,
                feedback: Some(FeedbackInput::Text("Review needed".into())),
            },
        )
        .await
        .unwrap();

        // s4: a1 published = 30 then draft retracted to None (unpublished change, published stays).
        save_grade(
            &mut tx,
            &owner,
            a1,
            s4.user_id(),
            GradeInput {
                score: Some("30".into()),
                feedback: None,
            },
        )
        .await
        .unwrap();
        publish_grades(&mut tx, &owner, a1, Students::Listed(vec![s4.user_id()]))
            .await
            .unwrap();
        save_grade(
            &mut tx,
            &owner,
            a1,
            s4.user_id(),
            GradeInput {
                score: None,
                feedback: None,
            },
        )
        .await
        .unwrap();

        tx.commit().await.unwrap();

        let mut conn = pool.acquire().await.unwrap();
        let inputs: crate::PeriodSuggestionInputs =
            crate::period_suggestion_inputs(&mut conn, GradingScale::Hundred, course.id)
                .await
                .unwrap();

        // Only visible published assignments enter `assignments`, with `top_module_id = m1.id`.
        assert_eq!(
            inputs.assignments,
            vec![
                crate::SuggestionAssignment {
                    assignment_id: a1,
                    top_module_id: m1.id,
                    group_key: Some(m1.id),
                    max_points: d("40"),
                    is_bonus: false,
                },
                crate::SuggestionAssignment {
                    assignment_id: a2,
                    top_module_id: m1.id,
                    group_key: Some(m1.id),
                    max_points: d("60"),
                    is_bonus: true,
                },
            ]
        );
        assert_eq!(inputs.groups.len(), 1);
        assert_eq!(inputs.groups[0].key, m1.id);

        // Draft scores never enter `published_scores`; unpublished items never enter either.
        assert_eq!(
            inputs.published_scores,
            HashMap::from([
                ((s1.user_id(), a1), d("35")),
                ((s2.user_id(), a1), d("40")),
                ((s4.user_id(), a1), d("30")),
            ])
        );

        // Unpublished draft assignments include only visible published assignments with pending changes.
        assert_eq!(
            inputs.unpublished_draft_assignments.get(&s1.user_id()),
            Some(&vec![a2])
        );
        let mut s2_drafts = inputs
            .unpublished_draft_assignments
            .get(&s2.user_id())
            .cloned()
            .unwrap_or_default();
        s2_drafts.sort();
        let mut expected_s2 = vec![a1, a2];
        expected_s2.sort();
        assert_eq!(s2_drafts, expected_s2);
        assert!(
            !inputs
                .unpublished_draft_assignments
                .contains_key(&s3.user_id())
        );
        assert_eq!(
            inputs.unpublished_draft_assignments.get(&s4.user_id()),
            Some(&vec![a1])
        );

        // Published totals computed via layout::compute match `published_totals` 1:1.
        let expected_totals = crate::published_totals(&mut conn, GradingScale::Hundred, course.id)
            .await
            .unwrap();
        for student in [&s1, &s2, &s3, &s4] {
            let entries: Vec<crate::Entry> = inputs
                .assignments
                .iter()
                .map(|a| crate::Entry {
                    assignment_id: a.assignment_id,
                    max_points: a.max_points,
                    is_bonus: a.is_bonus,
                    group: a.group_key,
                    score: inputs
                        .published_scores
                        .get(&(student.user_id(), a.assignment_id))
                        .copied(),
                })
                .collect();
            let outcome = crate::layout::compute(&inputs.settings, &inputs.groups, &entries);
            assert_eq!(outcome.total, expected_totals[&student.user_id()]);
        }

        // Twelve-point scale still returns visible assignments, published_scores, and draft IDs.
        let twelve_inputs =
            crate::period_suggestion_inputs(&mut conn, GradingScale::Twelve, course.id)
                .await
                .unwrap();
        assert_eq!(twelve_inputs.settings, crate::Settings::default());
        assert!(twelve_inputs.groups.is_empty());
        assert_eq!(
            twelve_inputs
                .assignments
                .iter()
                .map(|a| (a.assignment_id, a.top_module_id, a.group_key))
                .collect::<Vec<_>>(),
            vec![(a1, m1.id, None), (a2, m1.id, None)]
        );
        assert_eq!(twelve_inputs.published_scores, inputs.published_scores);
        assert_eq!(
            twelve_inputs.unpublished_draft_assignments,
            inputs.unpublished_draft_assignments
        );

        // Custom layout on Hundred maps group_key to the custom group or None when unsorted.
        let mut tx = pool.begin().await.unwrap();
        update_settings(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            SettingsPatch {
                target: Some("120".into()),
                pass_mark: Some(Some("60".into())),
                layout: Some(crate::Layout::Custom),
            },
        )
        .await
        .unwrap();
        let group_id = create_group(
            &mut tx,
            &owner,
            GradingScale::Hundred,
            course.id,
            GroupInput {
                title: Some("Labs".into()),
                cap: Some("30".into()),
                best_k: None,
                counts: true,
                bonus: false,
            },
            vec![a1],
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let custom_inputs =
            crate::period_suggestion_inputs(&mut conn, GradingScale::Hundred, course.id)
                .await
                .unwrap();
        assert_eq!(custom_inputs.settings.target, d("120"));
        assert_eq!(custom_inputs.settings.pass_mark, Some(d("60")));
        assert_eq!(custom_inputs.settings.layout, crate::Layout::Custom);
        assert_eq!(custom_inputs.groups.len(), 1);
        assert_eq!(custom_inputs.groups[0].key, group_id);
        assert_eq!(
            custom_inputs
                .assignments
                .iter()
                .map(|a| (a.assignment_id, a.group_key))
                .collect::<Vec<_>>(),
            vec![(a1, Some(group_id)), (a2, None)]
        );

        // Course with zero visible assignments still preserves custom settings on Hundred.
        let mut empty_tx = pool.begin().await.unwrap();
        let empty_course = create_course(
            &mut empty_tx,
            &owner,
            CourseTitle::parse("EmptySuggestionCourse").unwrap(),
            None,
            None,
        )
        .await
        .unwrap();
        update_settings(
            &mut empty_tx,
            &owner,
            GradingScale::Hundred,
            empty_course.id,
            SettingsPatch {
                target: Some("150".into()),
                pass_mark: Some(Some("75".into())),
                layout: None,
            },
        )
        .await
        .unwrap();
        empty_tx.commit().await.unwrap();

        let empty_inputs =
            crate::period_suggestion_inputs(&mut conn, GradingScale::Hundred, empty_course.id)
                .await
                .unwrap();
        assert_eq!(empty_inputs.settings.target, d("150"));
        assert_eq!(empty_inputs.settings.pass_mark, Some(d("75")));
        assert!(empty_inputs.assignments.is_empty());
        assert!(empty_inputs.published_scores.is_empty());
        assert!(empty_inputs.unpublished_draft_assignments.is_empty());
    })
    .await;
}
