use access::{
    Ability, AbilitySet, COURSE_ASSISTANT, COURSE_STUDENT, COURSE_TEACHER, CourseRole, FULL_ADMIN,
    UnitAbility, UnitRole,
};
use test_support::db_test;
use uuid::Uuid;

use crate::{abilities_of, ids, replace_core_abilities};

#[tokio::test]
async fn the_built_in_roles_are_seeded_with_the_fixed_ids() {
    db_test(async |pool| {
        let expected = [
            (ids::FULL_ADMIN, "institution", "full_admin", None, true),
            (
                ids::INSTITUTION_TEACHER,
                "institution",
                "teacher",
                None,
                false,
            ),
            (ids::UNIT_MANAGER, "unit", "manager", None, false),
            (ids::UNIT_VIEWER, "unit", "viewer", None, false),
            (
                ids::COURSE_TEACHER,
                "course",
                "teacher",
                Some("staff"),
                true,
            ),
            (
                ids::COURSE_ASSISTANT,
                "course",
                "assistant",
                Some("staff"),
                true,
            ),
            (
                ids::COURSE_STUDENT,
                "course",
                "student",
                Some("learner"),
                true,
            ),
        ];
        for (id, level, key, class, locked) in expected {
            let row = sqlx::query!(
                "SELECT level, key, class, locked FROM roles.roles WHERE id = $1",
                id
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(row.level, level, "{key}");
            assert_eq!(row.key.as_deref(), Some(key));
            assert_eq!(row.class.as_deref(), class, "{key}");
            assert_eq!(row.locked, locked, "{key}");
        }
        let count = sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM roles.roles"#)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 7);
    })
    .await;
}

#[tokio::test]
async fn the_seeded_abilities_equal_the_constants_of_access() {
    db_test(async |pool| {
        let mut conn = pool.acquire().await.unwrap();
        let expected = [
            (ids::FULL_ADMIN, FULL_ADMIN),
            (
                ids::INSTITUTION_TEACHER,
                AbilitySet::of(&[Ability::CoursesCreate]),
            ),
            (ids::COURSE_TEACHER, COURSE_TEACHER),
            (ids::COURSE_ASSISTANT, COURSE_ASSISTANT),
            (ids::COURSE_STUDENT, COURSE_STUDENT),
        ];
        for (id, set) in expected {
            assert_eq!(abilities_of(&mut conn, id).await.unwrap(), set, "{id}");
        }
        // The unit roles hold what an installation had stored (migration 0064): on a new one, the
        // switches that were on by default (migration 0055), and the baseline of every unit role.
        assert_eq!(
            abilities_of(&mut conn, ids::UNIT_VIEWER).await.unwrap(),
            UnitAbility::role_set([UnitAbility::ViewGrades])
        );
        assert_eq!(
            abilities_of(&mut conn, ids::UNIT_MANAGER).await.unwrap(),
            UnitAbility::role_set([
                UnitAbility::ViewGrades,
                UnitAbility::ManageRoster,
                UnitAbility::ManageCourses,
                UnitAbility::ManageUnits,
            ])
        );
    })
    .await;
}

#[tokio::test]
async fn every_seeded_ability_name_parses() {
    db_test(async |pool| {
        let names = sqlx::query_scalar!("SELECT ability FROM roles.role_abilities")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert!(!names.is_empty());
        for name in names {
            assert!(
                name.parse::<Ability>().is_ok(),
                "{name} is seeded but is no ability"
            );
        }
    })
    .await;
}

#[tokio::test]
async fn an_unregistered_stored_ability_is_ignored_and_survives_a_replace() {
    db_test(async |pool| {
        let mut conn = pool.acquire().await.unwrap();
        sqlx::query!(
            "INSERT INTO roles.role_abilities (role_id, ability) VALUES ($1, 'mod.thing')",
            ids::UNIT_VIEWER
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        // The role holds its converted core abilities, and `mod.thing` adds nothing to them.
        let before = UnitAbility::role_set([UnitAbility::ViewGrades]);
        assert_eq!(
            abilities_of(&mut conn, ids::UNIT_VIEWER).await.unwrap(),
            before
        );

        replace_core_abilities(
            &mut conn,
            ids::UNIT_VIEWER,
            AbilitySet::of(&[Ability::ContentEdit]),
        )
        .await
        .unwrap();

        assert_eq!(
            abilities_of(&mut conn, ids::UNIT_VIEWER).await.unwrap(),
            AbilitySet::of(&[Ability::ContentEdit])
        );
        let stored = sqlx::query_scalar!(
            r#"SELECT ability AS "ability!" FROM roles.role_abilities_of
               WHERE role_id = $1 ORDER BY ability"#,
            ids::UNIT_VIEWER
        )
        .fetch_all(&mut *conn)
        .await
        .unwrap();
        assert_eq!(stored, ["content.edit", "mod.thing"]);
    })
    .await;
}

#[tokio::test]
async fn replacing_the_abilities_of_a_role_leaves_the_other_roles_alone() {
    db_test(async |pool| {
        let mut conn = pool.acquire().await.unwrap();
        replace_core_abilities(&mut conn, ids::UNIT_MANAGER, AbilitySet::EMPTY)
            .await
            .unwrap();
        assert_eq!(
            abilities_of(&mut conn, ids::COURSE_TEACHER).await.unwrap(),
            COURSE_TEACHER
        );
    })
    .await;
}

#[tokio::test]
async fn a_role_has_one_id_per_level_and_key() {
    db_test(async |pool| {
        let error = sqlx::query!(
            "INSERT INTO roles.roles (id, level, key, locked) VALUES ($1, 'institution', 'teacher', false)",
            Uuid::now_v7()
        )
        .execute(&pool)
        .await
        .unwrap_err();
        assert!(
            error
                .as_database_error()
                .is_some_and(|error| error.is_unique_violation()),
            "{error}"
        );
    })
    .await;
}

#[test]
fn an_institution_role_of_the_api_is_a_kind_and_the_roles_that_stand_for_it() {
    use access::role_of;
    use common::{Kind, Role};

    assert_eq!(
        ids::of_role(Role::Admin),
        (Kind::Staff, Some(ids::FULL_ADMIN))
    );
    assert_eq!(
        ids::of_role(Role::Teacher),
        (Kind::Staff, Some(ids::INSTITUTION_TEACHER))
    );
    assert_eq!(ids::of_role(Role::Student), (Kind::Student, None));
    // The two directions agree: the role the API shows for what was stored is the role stored.
    for (role, abilities) in [
        (Role::Admin, FULL_ADMIN),
        (Role::Teacher, AbilitySet::of(&[Ability::CoursesCreate])),
        (Role::Student, AbilitySet::EMPTY),
    ] {
        assert_eq!(role_of(ids::of_role(role).0, abilities), role);
    }
}

#[test]
fn the_id_constants_map_back_to_their_roles() {
    for role in [UnitRole::Manager, UnitRole::Viewer] {
        assert_eq!(ids::unit_role_of(ids::unit_role(role)), Some(role));
    }
    for role in [
        CourseRole::Teacher,
        CourseRole::Assistant,
        CourseRole::Student,
    ] {
        assert_eq!(ids::course_role_of(ids::course_role(role)), Some(role));
    }
    assert_eq!(ids::unit_role_of(Uuid::now_v7()), None);
    assert_eq!(ids::course_role_of(Uuid::now_v7()), None);
    // A role of another level is no unit role, and the other way round.
    assert_eq!(ids::unit_role_of(ids::COURSE_TEACHER), None);
    assert_eq!(ids::course_role_of(ids::UNIT_MANAGER), None);
}
