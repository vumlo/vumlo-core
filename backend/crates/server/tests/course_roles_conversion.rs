//! Migration 0065 moves the course roles onto the role catalog (ADR-0101). These tests migrate to
//! 0064 by hand, write rows of the shape an installation has, run the rest, and read what came out.
//! The queries are runtime ones: the old shape is gone from the schema the macros check against.

mod common;

use std::collections::BTreeSet;

use common::bare_db_test;
use roles::ids;
use sqlx::PgPool;
use test_support::insert_user;
use uuid::Uuid;

async fn course(pool: &PgPool, owner: Uuid, title: &str) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO teaching.courses (id, title, owner_id, created_by) VALUES ($1, $2, $3, $3)",
    )
    .bind(id)
    .bind(title)
    .bind(owner)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// A membership of the shape before 0065: the role is a name.
async fn member(pool: &PgPool, course_id: Uuid, user_id: Uuid, role: &str) {
    sqlx::query("INSERT INTO teaching.memberships (course_id, user_id, role) VALUES ($1, $2, $3)")
        .bind(course_id)
        .bind(user_id)
        .bind(role)
        .execute(pool)
        .await
        .unwrap();
}

/// The roster as (user, role id, class, source).
async fn roster(pool: &PgPool, course_id: Uuid) -> BTreeSet<(Uuid, Uuid, String, String)> {
    sqlx::query_as(
        "SELECT user_id, role_id, class, source FROM teaching.effective_members
         WHERE course_id = $1",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .collect()
}

#[tokio::test]
async fn the_memberships_are_converted_and_the_roster_keeps_its_people() {
    bare_db_test(async |pool| {
        db::MIGRATOR.run_to(64, &pool).await.unwrap();
        let admin = insert_user(&pool, "admin@x.edu", "admin").await;
        let teacher = insert_user(&pool, "t@x.edu", "teacher").await;
        let assistant = insert_user(&pool, "a@x.edu", "teacher").await;
        let direct = insert_user(&pool, "d@x.edu", "student").await;
        let from_group = insert_user(&pool, "g@x.edu", "student").await;
        let excluded = insert_user(&pool, "x@x.edu", "student").await;
        let both = insert_user(&pool, "b@x.edu", "student").await;
        let disabled = insert_user(&pool, "off@x.edu", "student").await;
        let disabled_assistant = insert_user(&pool, "offa@x.edu", "teacher").await;
        for user in [disabled, disabled_assistant] {
            sqlx::query("UPDATE auth.users SET status = 'disabled' WHERE id = $1")
                .bind(user)
                .execute(&pool)
                .await
                .unwrap();
        }

        let course_id = course(&pool, teacher, "Algebra").await;
        member(&pool, course_id, teacher, "teacher").await;
        member(&pool, course_id, assistant, "assistant").await;
        member(&pool, course_id, disabled_assistant, "assistant").await;
        member(&pool, course_id, direct, "student").await;
        member(&pool, course_id, both, "student").await;
        member(&pool, course_id, disabled, "student").await;

        // A group linked to the course brings three students; one is excluded, one is also direct.
        let group = Uuid::now_v7();
        sqlx::query("INSERT INTO org.groups (id, name) VALUES ($1, 'G1')")
            .bind(group)
            .execute(&pool)
            .await
            .unwrap();
        for user in [from_group, excluded, both] {
            sqlx::query("INSERT INTO org.group_members (group_id, user_id) VALUES ($1, $2)")
                .bind(group)
                .bind(user)
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::query(
            "INSERT INTO teaching.course_groups (id, course_id, group_id, created_by)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(Uuid::now_v7())
        .bind(course_id)
        .bind(group)
        .bind(admin)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO teaching.course_exclusions (course_id, user_id, created_by)
             VALUES ($1, $2, $3)",
        )
        .bind(course_id)
        .bind(excluded)
        .bind(admin)
        .execute(&pool)
        .await
        .unwrap();

        db::MIGRATOR.run(&pool).await.unwrap();

        let held: BTreeSet<(Uuid, Uuid, String)> = sqlx::query_as(
            "SELECT user_id, role_id, role_level FROM teaching.memberships WHERE course_id = $1",
        )
        .bind(course_id)
        .fetch_all(&pool)
        .await
        .unwrap()
        .into_iter()
        .collect();
        let course_level = || "course".to_owned();
        assert_eq!(
            held,
            BTreeSet::from([
                (teacher, ids::COURSE_TEACHER, course_level()),
                (assistant, ids::COURSE_ASSISTANT, course_level()),
                (disabled_assistant, ids::COURSE_ASSISTANT, course_level()),
                (direct, ids::COURSE_STUDENT, course_level()),
                (both, ids::COURSE_STUDENT, course_level()),
                (disabled, ids::COURSE_STUDENT, course_level()),
            ])
        );

        // The roster is who it was: the disabled student and the excluded one are off it, a
        // disabled assistant stays on it, and a student who is both direct and in the group
        // appears once, as direct.
        let staff = || "staff".to_owned();
        let learner = || "learner".to_owned();
        assert_eq!(
            roster(&pool, course_id).await,
            BTreeSet::from([
                (teacher, ids::COURSE_TEACHER, staff(), "direct".to_owned()),
                (
                    assistant,
                    ids::COURSE_ASSISTANT,
                    staff(),
                    "direct".to_owned()
                ),
                (
                    disabled_assistant,
                    ids::COURSE_ASSISTANT,
                    staff(),
                    "direct".to_owned()
                ),
                (direct, ids::COURSE_STUDENT, learner(), "direct".to_owned()),
                (both, ids::COURSE_STUDENT, learner(), "direct".to_owned()),
                (
                    from_group,
                    ids::COURSE_STUDENT,
                    learner(),
                    "group".to_owned()
                ),
            ])
        );

        // The old shape is gone.
        let columns: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM information_schema.columns
             WHERE table_schema = 'teaching' AND table_name = 'memberships'
               AND column_name = 'role'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(columns, 0);
    })
    .await;
}

#[tokio::test]
async fn a_teacher_who_holds_a_student_membership_is_a_learner_there() {
    bare_db_test(async |pool| {
        db::MIGRATOR.run_to(64, &pool).await.unwrap();
        let owner = insert_user(&pool, "o@x.edu", "teacher").await;
        let visitor = insert_user(&pool, "v@x.edu", "teacher").await;
        let own = course(&pool, visitor, "Taught").await;
        let other = course(&pool, owner, "Attended").await;
        member(&pool, own, visitor, "teacher").await;
        member(&pool, other, visitor, "student").await;

        db::MIGRATOR.run(&pool).await.unwrap();

        assert_eq!(
            roster(&pool, other).await,
            BTreeSet::from([(
                visitor,
                ids::COURSE_STUDENT,
                "learner".to_owned(),
                "direct".to_owned()
            )])
        );
        assert_eq!(
            roster(&pool, own).await,
            BTreeSet::from([(
                visitor,
                ids::COURSE_TEACHER,
                "staff".to_owned(),
                "direct".to_owned()
            )])
        );
    })
    .await;
}

#[tokio::test]
async fn a_course_membership_with_a_unit_role_is_refused_by_the_database() {
    bare_db_test(async |pool| {
        db::MIGRATOR.run(&pool).await.unwrap();
        let owner = insert_user(&pool, "o@x.edu", "teacher").await;
        let other = insert_user(&pool, "p@x.edu", "student").await;
        let course_id = course(&pool, owner, "Algebra").await;

        // The level of the pair is `course`: a unit role does not match the foreign key at that
        // level, and a pair that says `unit` does not match the check.
        for (level, code) in [("course", "23503"), ("unit", "23514")] {
            let refused = sqlx::query(
                "INSERT INTO teaching.memberships (course_id, user_id, role_id, role_level)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(course_id)
            .bind(other)
            .bind(ids::UNIT_MANAGER)
            .bind(level)
            .execute(&pool)
            .await
            .expect_err("a unit role was accepted as a course role");
            let refused = refused.as_database_error().expect("a database error");
            assert_eq!(refused.code().as_deref(), Some(code), "{refused}");
        }
    })
    .await;
}
