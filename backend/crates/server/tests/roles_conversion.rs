//! Migration 0064 moves the unit roles onto the role catalog (ADR-0101). These tests migrate to 0062
//! by hand, write rows of the shape an installation has, run the rest, and read what came out. The
//! queries are runtime ones: the old shape is gone from the schema the macros check against.

mod common;

use std::collections::BTreeSet;

use access::{AbilitySet, UNIT_BASELINE, UnitAbility};
use common::{bare_db_test, db_test, old_user};
use roles::ids;
use sqlx::PgPool;
use test_support::insert_user;
use uuid::Uuid;

/// The names of a set, sorted, as the catalog and `org.unit_grants` hold them.
fn names(set: AbilitySet) -> Vec<String> {
    let mut names: Vec<String> = set.iter().map(|a| a.as_str().to_owned()).collect();
    names.sort();
    names
}

async fn unit(pool: &PgPool, parent: Option<Uuid>, name: &str) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO org.units (id, parent_id, name) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(parent)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
    id
}

/// The abilities the catalog holds for a role, sorted.
async fn role_abilities(pool: &PgPool, role_id: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT ability FROM roles.role_abilities WHERE role_id = $1 ORDER BY ability",
    )
    .bind(role_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn the_unit_roles_are_converted_with_the_switches_they_had() {
    bare_db_test(async |pool| {
        db::MIGRATOR.run_to(62, &pool).await.unwrap();
        old_user(&pool, "admin@x.edu", "admin").await;
        let teacher_a = old_user(&pool, "a@x.edu", "teacher").await;
        let teacher_b = old_user(&pool, "b@x.edu", "teacher").await;
        let parent = unit(&pool, None, "Parent").await;
        let child = unit(&pool, Some(parent), "Child").await;

        // Not the defaults: a manager with every switch, a viewer with none.
        sqlx::query("DELETE FROM org.unit_role_abilities")
            .execute(&pool)
            .await
            .unwrap();
        for switch in UnitAbility::ALL {
            sqlx::query(
                "INSERT INTO org.unit_role_abilities (role, ability) VALUES ('manager', $1)",
            )
            .bind(switch.as_str())
            .execute(&pool)
            .await
            .unwrap();
        }
        for (unit_id, user_id, role) in
            [(parent, teacher_a, "manager"), (child, teacher_b, "viewer")]
        {
            sqlx::query("INSERT INTO org.unit_roles (unit_id, user_id, role) VALUES ($1, $2, $3)")
                .bind(unit_id)
                .bind(user_id)
                .bind(role)
                .execute(&pool)
                .await
                .unwrap();
        }

        db::MIGRATOR.run(&pool).await.unwrap();

        let held: Vec<(Uuid, Uuid, Uuid, String)> = sqlx::query_as(
            "SELECT unit_id, user_id, role_id, role_level FROM org.unit_roles ORDER BY user_id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let mut expected = vec![
            (parent, teacher_a, ids::UNIT_MANAGER, "unit".to_owned()),
            (child, teacher_b, ids::UNIT_VIEWER, "unit".to_owned()),
        ];
        expected.sort_by_key(|row| row.1);
        assert_eq!(held, expected);

        let manager = names(UnitAbility::role_set(UnitAbility::ALL));
        let viewer = names(UNIT_BASELINE);
        assert_eq!(role_abilities(&pool, ids::UNIT_MANAGER).await, manager);
        assert_eq!(role_abilities(&pool, ids::UNIT_VIEWER).await, viewer);

        let grants: BTreeSet<(Uuid, Uuid, Vec<String>)> =
            sqlx::query_as::<_, (Uuid, Uuid, Vec<String>)>(
                "SELECT user_id, unit_id, abilities FROM org.unit_grants",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
            .into_iter()
            .map(|(user_id, unit_id, mut abilities)| {
                abilities.sort();
                (user_id, unit_id, abilities)
            })
            .collect();
        assert_eq!(
            grants,
            BTreeSet::from([
                (teacher_a, parent, manager.clone()),
                (teacher_a, child, manager),
                (teacher_b, child, viewer),
            ])
        );

        // The old shape is gone.
        let columns: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM information_schema.columns
             WHERE table_schema = 'org' AND table_name = 'unit_roles' AND column_name = 'role'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(columns, 0);
        let table: Option<String> =
            sqlx::query_scalar("SELECT to_regclass('org.unit_role_abilities')::text")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(table, None);
    })
    .await;
}

#[tokio::test]
async fn each_switch_converts_to_the_abilities_access_gives_it() {
    for switch in UnitAbility::ALL {
        bare_db_test(async |pool| {
            db::MIGRATOR.run_to(62, &pool).await.unwrap();
            sqlx::query("DELETE FROM org.unit_role_abilities")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO org.unit_role_abilities (role, ability) VALUES ('viewer', $1)",
            )
            .bind(switch.as_str())
            .execute(&pool)
            .await
            .unwrap();

            db::MIGRATOR.run(&pool).await.unwrap();

            assert_eq!(
                role_abilities(&pool, ids::UNIT_VIEWER).await,
                names(UnitAbility::role_set([switch])),
                "{}",
                switch.as_str()
            );
            assert_eq!(
                role_abilities(&pool, ids::UNIT_MANAGER).await,
                names(UNIT_BASELINE),
                "a role with no switch holds the baseline"
            );
        })
        .await;
    }
}

#[tokio::test]
async fn a_unit_role_cannot_point_at_a_role_of_another_level() {
    db_test(async |pool| {
        let user = insert_user(&pool, "t@x.edu", "teacher").await;
        let parent = unit(&pool, None, "Parent").await;

        let error = sqlx::query(
            "INSERT INTO org.unit_roles (unit_id, user_id, role_id) VALUES ($1, $2, $3)",
        )
        .bind(parent)
        .bind(user)
        .bind(ids::COURSE_TEACHER)
        .execute(&pool)
        .await
        .unwrap_err();
        assert!(
            error
                .as_database_error()
                .is_some_and(|error| error.is_foreign_key_violation()),
            "{error}"
        );
    })
    .await;
}
