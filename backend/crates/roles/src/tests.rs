use access::{
    Ability, AbilitySet, COURSE_ASSISTANT, COURSE_STUDENT, COURSE_TEACHER, CourseRole, FULL_ADMIN,
    UnitAbility, UnitRole,
};
use test_support::db_test;
use uuid::Uuid;

use crate::{abilities_of, all_of_level, ids, replace_core_abilities};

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

#[tokio::test]
async fn a_role_is_checked_against_its_level() {
    use access::Level;

    db_test(async |pool| {
        let mut conn = pool.acquire().await.unwrap();
        let both = [ids::FULL_ADMIN, ids::INSTITUTION_TEACHER];
        assert!(
            all_of_level(&mut conn, &both, Level::Institution)
                .await
                .unwrap()
        );
        assert!(
            all_of_level(&mut conn, &[], Level::Institution)
                .await
                .unwrap(),
            "no role is a set of institution roles"
        );
        assert!(
            all_of_level(
                &mut conn,
                &[ids::FULL_ADMIN, ids::FULL_ADMIN],
                Level::Institution
            )
            .await
            .unwrap(),
            "a role named twice is one role"
        );
        for other in [ids::COURSE_TEACHER, ids::UNIT_MANAGER, Uuid::now_v7()] {
            assert!(
                !all_of_level(&mut conn, &[ids::FULL_ADMIN, other], Level::Institution)
                    .await
                    .unwrap(),
                "{other} is no institution role"
            );
        }
        assert!(
            !all_of_level(&mut conn, &[ids::FULL_ADMIN], Level::Course)
                .await
                .unwrap()
        );
    })
    .await;
}

#[tokio::test]
async fn the_catalog_lists_the_institution_first_and_each_level_by_key() {
    use access::Level;

    db_test(async |pool| {
        let mut conn = pool.acquire().await.unwrap();
        let all = crate::repo::list(&mut conn, None).await.unwrap();
        let order: Vec<_> = all
            .iter()
            .map(|role| (role.level, role.key.as_deref().unwrap_or("")))
            .collect();
        assert_eq!(
            order,
            [
                (Level::Institution, "full_admin"),
                (Level::Institution, "teacher"),
                (Level::Unit, "manager"),
                (Level::Unit, "viewer"),
                (Level::Course, "assistant"),
                (Level::Course, "student"),
                (Level::Course, "teacher"),
            ]
        );
        let course = crate::repo::list(&mut conn, Some(Level::Course))
            .await
            .unwrap();
        assert_eq!(course.len(), 3);
        assert!(course.iter().all(|role| role.class.is_some()));
    })
    .await;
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
