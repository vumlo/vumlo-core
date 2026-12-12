//! Migration 0066 moves the institution roles onto the role catalog (ADR-0101): a person has a
//! `kind` and holds roles in `auth.user_roles`, and `auth.users.role` is gone. These tests migrate to
//! 0065 by hand, write rows of the shape an installation has, run the rest, and read what came out.
//! The queries are runtime ones: the old shape is gone from the schema the macros check against.

mod common;

use std::collections::BTreeSet;

use access::FULL_ADMIN;
use common::{bare_db_test, db_test, old_user};
use roles::ids;
use sqlx::PgPool;
use test_support::insert_user;
use uuid::Uuid;

async fn disable(pool: &PgPool, user: Uuid) {
    sqlx::query("UPDATE auth.users SET status = 'disabled' WHERE id = $1")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_institution_roles_are_converted() {
    bare_db_test(async |pool| {
        db::MIGRATOR.run_to(65, &pool).await.unwrap();
        let admin = old_user(&pool, "admin@x.edu", "admin").await;
        let teacher = old_user(&pool, "t@x.edu", "teacher").await;
        let disabled_teacher = old_user(&pool, "off@x.edu", "teacher").await;
        let student = old_user(&pool, "s@x.edu", "student").await;
        disable(&pool, disabled_teacher).await;

        db::MIGRATOR.run(&pool).await.unwrap();

        let kinds: BTreeSet<(Uuid, String)> = sqlx::query_as("SELECT id, kind FROM auth.users")
            .fetch_all(&pool)
            .await
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(
            kinds,
            BTreeSet::from([
                (admin, "staff".to_owned()),
                (teacher, "staff".to_owned()),
                (disabled_teacher, "staff".to_owned()),
                (student, "student".to_owned()),
            ])
        );

        let held: BTreeSet<(Uuid, Uuid, String)> =
            sqlx::query_as("SELECT user_id, role_id, role_level FROM auth.user_roles")
                .fetch_all(&pool)
                .await
                .unwrap()
                .into_iter()
                .collect();
        let level = || "institution".to_owned();
        assert_eq!(
            held,
            BTreeSet::from([
                (admin, ids::FULL_ADMIN, level()),
                (teacher, ids::INSTITUTION_TEACHER, level()),
                (disabled_teacher, ids::INSTITUTION_TEACHER, level()),
            ])
        );

        // The old shape is gone.
        let columns: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM information_schema.columns
             WHERE table_schema = 'auth' AND table_name IN ('users', 'people') AND column_name = 'role'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(columns, 0);
    })
    .await;
}

#[tokio::test]
async fn the_people_view_carries_kind_and_abilities() {
    bare_db_test(async |pool| {
        db::MIGRATOR.run_to(65, &pool).await.unwrap();
        let admin = old_user(&pool, "admin@x.edu", "admin").await;
        let teacher = old_user(&pool, "t@x.edu", "teacher").await;
        let student = old_user(&pool, "s@x.edu", "student").await;

        db::MIGRATOR.run(&pool).await.unwrap();

        let people: Vec<(Uuid, String, Vec<String>)> =
            sqlx::query_as("SELECT id, kind, abilities FROM auth.people")
                .fetch_all(&pool)
                .await
                .unwrap();
        let of = |id: Uuid| {
            let (_, kind, mut abilities) = people.iter().find(|row| row.0 == id).unwrap().clone();
            abilities.sort();
            (kind, abilities)
        };
        let mut full: Vec<String> = FULL_ADMIN.iter().map(|a| a.as_str().to_owned()).collect();
        full.sort();
        assert_eq!(of(admin), ("staff".to_owned(), full));
        assert_eq!(
            of(teacher),
            ("staff".to_owned(), vec!["courses.create".to_owned()])
        );
        assert_eq!(of(student), ("student".to_owned(), Vec::<String>::new()));
    })
    .await;
}

#[tokio::test]
async fn the_roster_still_brings_active_group_students_only() {
    bare_db_test(async |pool| {
        db::MIGRATOR.run_to(65, &pool).await.unwrap();
        let owner = old_user(&pool, "o@x.edu", "teacher").await;
        let active = old_user(&pool, "a@x.edu", "student").await;
        let off = old_user(&pool, "off@x.edu", "student").await;
        let staff_member = old_user(&pool, "m@x.edu", "teacher").await;
        disable(&pool, off).await;

        let course = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO teaching.courses (id, title, owner_id, created_by) VALUES ($1, 'C', $2, $2)",
        )
        .bind(course)
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        let group = Uuid::now_v7();
        sqlx::query("INSERT INTO org.groups (id, name) VALUES ($1, 'G1')")
            .bind(group)
            .execute(&pool)
            .await
            .unwrap();
        for user in [active, off, staff_member] {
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
        .bind(course)
        .bind(group)
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();

        db::MIGRATOR.run(&pool).await.unwrap();

        let roster: Vec<(Uuid, Uuid, String, String)> = sqlx::query_as(
            "SELECT user_id, role_id, class, source FROM teaching.effective_members
             WHERE course_id = $1",
        )
        .bind(course)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            roster,
            vec![(
                active,
                ids::COURSE_STUDENT,
                "learner".to_owned(),
                "group".to_owned()
            )]
        );
    })
    .await;
}

#[tokio::test]
async fn a_person_cannot_hold_a_role_of_another_level_as_an_institution_role() {
    db_test(async |pool| {
        let user = insert_user(&pool, "t@x.edu", "teacher").await;

        // The level of the pair is `institution`: a unit role does not match the foreign key at
        // that level, and a pair that says `unit` does not match the check.
        for (level, code) in [("institution", "23503"), ("unit", "23514")] {
            let refused = sqlx::query(
                "INSERT INTO auth.user_roles (user_id, role_id, role_level) VALUES ($1, $2, $3)",
            )
            .bind(user)
            .bind(ids::UNIT_MANAGER)
            .bind(level)
            .execute(&pool)
            .await
            .expect_err("a unit role was accepted as an institution role");
            let refused = refused.as_database_error().expect("a database error");
            assert_eq!(refused.code().as_deref(), Some(code), "{refused}");
        }
    })
    .await;
}
