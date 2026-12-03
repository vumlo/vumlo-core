use std::collections::HashMap;

use sqlx::PgPool;
use sqlx::types::Decimal;
use uuid::Uuid;

use super::*;
use access::{Actor, CourseRole};
use activity::{EffectiveProfiles, MaxPoints, types::no_submission};
use auth::{self, Email, NewUser, PersonName};
use common::Role;
use content::{
    Assignment, ContentTitle, ItemRules, NewItemInput, begin_create_item, create_module,
    finish_create_item, publish_item, publish_module,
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
            role,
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
