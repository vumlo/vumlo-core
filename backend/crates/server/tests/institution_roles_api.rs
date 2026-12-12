//! ADR-0101, slice 2a-1: the API describes a person by their kind, the ids of the institution roles
//! they hold and what counts for them in a session, never by a role name; the catalog says what
//! the ids are.

mod common;

use ::access::Ability;
use ::access::test_support::Role;
use common::{Env, db_test};
use roles::ids::{COURSE_STUDENT, FULL_ADMIN, INSTITUTION_TEACHER, UNIT_MANAGER};
use serde_json::{Value, json};
use uuid::Uuid;

/// The names in `can` that only the console holds.
fn console_names_in(can: &Value) -> Vec<String> {
    let console = Ability::console_names();
    can.as_array()
        .expect("can is a list")
        .iter()
        .filter_map(|name| name.as_str())
        .filter(|name| console.contains(name))
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn a_person_is_described_by_kind_and_role_ids() {
    db_test(async |pool| {
        let env = Env::new(pool).await;
        let admin = env.user("admin@x.edu", Role::Admin).await;
        let teacher = env.user("teacher@x.edu", Role::Teacher).await;
        let student = env.user("student@x.edu", Role::Student).await;

        for (account, kind, held) in [
            (&admin, "staff", json!([FULL_ADMIN])),
            (&teacher, "staff", json!([INSTITUTION_TEACHER])),
            (&student, "student", json!([])),
        ] {
            let me = env.ok("GET", &account.token, "/me", None, 200).await;
            assert_eq!(me["kind"], kind, "{me}");
            assert_eq!(me["roles"], held, "{me}");
            assert!(me.get("role").is_none(), "no role name any more: {me}");
        }
        // The console lists them the same way.
        let people = env
            .ok("GET", &admin.token, "/admin/users?limit=100", None, 200)
            .await;
        for person in people["items"].as_array().unwrap() {
            assert!(person.get("role").is_none(), "{person}");
            assert!(
                person["kind"].is_string() && person["roles"].is_array(),
                "{person}"
            );
        }
    })
    .await;
}

#[tokio::test]
async fn me_says_what_counts_in_this_session() {
    db_test(async |pool| {
        let env = Env::new(pool).await;
        // An administrator's app session runs any course and none of the administration; their
        // console session holds the administration. Either way they may open the console.
        let in_app = env.app_user("app@x.edu", Role::Admin).await;
        let me = env.ok("GET", &in_app.token, "/me", None, 200).await;
        assert_eq!(me["console"], true, "{me}");
        assert!(
            me["can"]
                .as_array()
                .unwrap()
                .contains(&json!("courses.view_all")),
            "{me}"
        );
        assert!(console_names_in(&me["can"]).is_empty(), "{me}");

        let in_console = env.user("console@x.edu", Role::Admin).await;
        let me = env.ok("GET", &in_console.token, "/me", None, 200).await;
        assert_eq!(me["console"], true, "{me}");
        assert!(
            me["can"]
                .as_array()
                .unwrap()
                .contains(&json!("people.manage")),
            "{me}"
        );

        let teacher = env.user("teacher@x.edu", Role::Teacher).await;
        let me = env.ok("GET", &teacher.token, "/me", None, 200).await;
        assert_eq!(me["can"], json!(["courses.create"]), "{me}");
        assert_eq!(me["console"], false, "{me}");

        let student = env.user("student@x.edu", Role::Student).await;
        let me = env.ok("GET", &student.token, "/me", None, 200).await;
        assert_eq!(me["can"], json!([]), "{me}");
        assert_eq!(me["console"], false, "{me}");
    })
    .await;
}

async fn person(env: &Env, token: &str, id: Uuid) -> Value {
    let page = env
        .ok("GET", token, "/admin/users?limit=100", None, 200)
        .await;
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["id"] == json!(id))
        .cloned()
        .expect("the person is listed")
}

#[tokio::test]
async fn kind_and_roles_are_changed_together() {
    db_test(async |pool| {
        let env = Env::new(pool).await;
        let admin = env.user("admin@x.edu", Role::Admin).await;
        let teacher = env.user("teacher@x.edu", Role::Teacher).await;
        let path = format!("/admin/users/{}", teacher.id);

        // A student who keeps a staff role would be staff again by the back door: refused, and
        // nothing is written.
        let refused = env
            .call(
                "PATCH",
                &admin.token,
                &path,
                Some(json!({"kind": "student"})),
            )
            .await;
        assert_eq!(
            refused.status,
            409,
            "{}",
            String::from_utf8_lossy(&refused.body)
        );
        let now = person(&env, &admin.token, teacher.id).await;
        assert_eq!(
            (&now["kind"], &now["roles"]),
            (&json!("staff"), &json!([INSTITUTION_TEACHER]))
        );

        // Sent together with the roles that go with it, the change is made.
        let changed = env
            .ok(
                "PATCH",
                &admin.token,
                &path,
                Some(json!({"kind": "student", "roles": []})),
                200,
            )
            .await;
        assert_eq!(
            (&changed["kind"], &changed["roles"]),
            (&json!("student"), &json!([]))
        );
        let now = person(&env, &admin.token, teacher.id).await;
        assert_eq!(
            (&now["kind"], &now["roles"]),
            (&json!("student"), &json!([]))
        );

        // And back: a staff member again, with the role they are given.
        let back = env
            .ok(
                "PATCH",
                &admin.token,
                &path,
                Some(json!({"kind": "staff", "roles": [INSTITUTION_TEACHER]})),
                200,
            )
            .await;
        assert_eq!(back["roles"], json!([INSTITUTION_TEACHER]));
    })
    .await;
}

#[tokio::test]
async fn only_institution_roles_are_given() {
    db_test(async |pool| {
        let env = Env::new(pool).await;
        let admin = env.user("admin@x.edu", Role::Admin).await;
        let teacher = env.user("teacher@x.edu", Role::Teacher).await;
        let path = format!("/admin/users/{}", teacher.id);

        for (what, wrong) in [
            ("a course role", COURSE_STUDENT),
            ("a unit role", UNIT_MANAGER),
            ("no role at all", Uuid::now_v7()),
        ] {
            let response = env
                .call(
                    "PATCH",
                    &admin.token,
                    &path,
                    Some(json!({"roles": [wrong]})),
                )
                .await;
            assert_eq!(
                response.status,
                422,
                "{what}: {}",
                String::from_utf8_lossy(&response.body)
            );
            let problem = response.problem(422);
            assert!(
                problem.errors.iter().any(|error| error.field == "roles"),
                "{what}: {problem:?}"
            );
            let now = person(&env, &admin.token, teacher.id).await;
            assert_eq!(
                now["roles"],
                json!([INSTITUTION_TEACHER]),
                "{what}: nothing written"
            );
        }

        // The same on creation.
        let created = env
            .call(
                "POST",
                &admin.token,
                "/admin/users",
                Some(json!({
                    "email": "new@x.edu", "name": "New", "surname": "Person",
                    "kind": "staff", "roles": [COURSE_STUDENT]
                })),
            )
            .await;
        assert_eq!(
            created.status,
            422,
            "{}",
            String::from_utf8_lossy(&created.body)
        );
    })
    .await;
}

#[tokio::test]
async fn the_last_full_administrator_stays() {
    db_test(async |pool| {
        let env = Env::new(pool).await;
        let admin = env.user("admin@x.edu", Role::Admin).await;
        let path = format!("/admin/users/{}", admin.id);

        for (what, body) in [
            (
                "a role that is not the full administrator",
                json!({"roles": [INSTITUTION_TEACHER]}),
            ),
            ("no role", json!({"roles": []})),
            (
                "a student with no role",
                json!({"kind": "student", "roles": []}),
            ),
            ("a student who keeps the role", json!({"kind": "student"})),
            ("disabled", json!({"status": "disabled"})),
        ] {
            let response = env.call("PATCH", &admin.token, &path, Some(body)).await;
            assert_eq!(
                response.status,
                409,
                "{what}: {}",
                String::from_utf8_lossy(&response.body)
            );
            let now = person(&env, &admin.token, admin.id).await;
            assert_eq!(
                (&now["kind"], &now["roles"], &now["status"]),
                (&json!("staff"), &json!([FULL_ADMIN]), &json!("active")),
                "{what}: nothing written"
            );
        }

        // With a second full administrator the first may be demoted.
        let other = env.user("other@x.edu", Role::Admin).await;
        env.ok(
            "PATCH",
            &admin.token,
            &format!("/admin/users/{}", other.id),
            Some(json!({"roles": [INSTITUTION_TEACHER]})),
            200,
        )
        .await;
        // And now the first is the last again.
        let response = env
            .call(
                "PATCH",
                &admin.token,
                &path,
                Some(json!({"roles": [INSTITUTION_TEACHER]})),
            )
            .await;
        assert_eq!(response.status, 409);
    })
    .await;
}

#[tokio::test]
async fn people_are_listed_by_kind_and_role() {
    db_test(async |pool| {
        let env = Env::new(pool).await;
        let admin = env.user("admin@x.edu", Role::Admin).await;
        let teacher = env.user("teacher@x.edu", Role::Teacher).await;
        let student = env.user("student@x.edu", Role::Student).await;

        let ids = |page: Value| -> Vec<Uuid> {
            let mut ids: Vec<Uuid> = page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|person| person["id"].as_str().unwrap().parse().unwrap())
                .collect();
            ids.sort();
            ids
        };
        let sorted = |mut ids: Vec<Uuid>| {
            ids.sort();
            ids
        };
        let by = |query: String| {
            let env = &env;
            let token = admin.token.clone();
            async move {
                ids(env
                    .ok("GET", &token, &format!("/admin/users?{query}"), None, 200)
                    .await)
            }
        };
        assert_eq!(
            by("kind=staff".into()).await,
            sorted(vec![admin.id, teacher.id])
        );
        assert_eq!(by("kind=student".into()).await, vec![student.id]);
        assert_eq!(
            by(format!("role_id={INSTITUTION_TEACHER}")).await,
            vec![teacher.id]
        );
        assert_eq!(by(format!("role_id={FULL_ADMIN}")).await, vec![admin.id]);
        assert_eq!(
            by(format!("kind=student&role_id={FULL_ADMIN}")).await,
            Vec::<Uuid>::new()
        );
    })
    .await;
}

#[tokio::test]
async fn the_summary_counts_people_by_kind_and_role() {
    db_test(async |pool| {
        let env = Env::new(pool).await;
        let admin = env.user("admin@x.edu", Role::Admin).await;
        env.user("t1@x.edu", Role::Teacher).await;
        env.user("t2@x.edu", Role::Teacher).await;
        env.user("s1@x.edu", Role::Student).await;

        let summary = env
            .ok("GET", &admin.token, "/admin/users/summary", None, 200)
            .await;
        assert_eq!(
            (
                &summary["all"],
                &summary["student"],
                &summary["staff"],
                &summary["disabled"]
            ),
            (&json!(4), &json!(1), &json!(3), &json!(0)),
            "{summary}"
        );
        let count_of = |role: Uuid| {
            summary["by_role"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["role_id"] == json!(role))
                .map(|row| row["count"].clone())
        };
        assert_eq!(count_of(FULL_ADMIN), Some(json!(1)), "{summary}");
        assert_eq!(count_of(INSTITUTION_TEACHER), Some(json!(2)), "{summary}");
        assert!(
            summary.get("teacher").is_none() && summary.get("admin").is_none(),
            "{summary}"
        );
    })
    .await;
}

#[tokio::test]
async fn the_catalog_lists_roles_by_level() {
    db_test(async |pool| {
        let env = Env::new(pool).await;
        let student = env.user("student@x.edu", Role::Student).await;

        let institution = env
            .ok("GET", &student.token, "/roles?level=institution", None, 200)
            .await;
        let shown: Vec<_> = institution["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|role| {
                (
                    role["id"].clone(),
                    role["key"].clone(),
                    role["level"].clone(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                (json!(FULL_ADMIN), json!("full_admin"), json!("institution")),
                (
                    json!(INSTITUTION_TEACHER),
                    json!("teacher"),
                    json!("institution")
                ),
            ]
        );

        let course = env
            .ok("GET", &student.token, "/roles?level=course", None, 200)
            .await;
        let classes: Vec<_> = course["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|role| {
                (
                    role["key"].as_str().unwrap().to_owned(),
                    role["class"].clone(),
                )
            })
            .collect();
        assert_eq!(
            classes,
            [
                ("assistant".to_owned(), json!("staff")),
                ("student".to_owned(), json!("learner")),
                ("teacher".to_owned(), json!("staff")),
            ]
        );

        let everything = env.ok("GET", &student.token, "/roles", None, 200).await;
        assert_eq!(everything["items"].as_array().unwrap().len(), 7);

        let signed_out = env.http.get("/roles").send().await;
        assert_eq!(signed_out.status, 401);
    })
    .await;
}
