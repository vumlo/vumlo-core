//! ADR-0075 and ADR-0076: the events a plugin can subscribe to, from the change that causes each to
//! the delivery that is owed, and the announcements one of them is about. A plugin is owed only
//! what it subscribed to, only for the courses it reaches, and an event holds ids and a time.

mod common;

use ::access::test_support::Role;
use access::{CourseScope, Scope};
use common::{Account, Env, db_test, id_of, spawn_app, test_settings};
use plugins::{Installed, parse_manifest};
use serde_json::{Value, json};
use server::app::AppState;
use sqlx::PgPool;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use uuid::Uuid;
use vumlo_config::Secret;

// Existing tests in this file assert exact event sequences on submission/quiz actions, so keep
// ALL_EVENTS at the original 9 events even though `plugins::SUBSCRIBABLE` has 11 entries.
const ALL_EVENTS: [&str; 9] = [
    "submission.submitted",
    "grade.published",
    "plugin.settings.changed",
    "assignment.created",
    "assignment.updated",
    "assignment.deadline_changed",
    "enrollment.changed",
    "attempt.autograded",
    "announcement.published",
];

struct World {
    env: Env,
    state: AppState,
    teacher: Account,
    student: Account,
    other_student: Account,
    admin: Account,
    course: Uuid,
    module: Uuid,
}

async fn world(pool: PgPool) -> World {
    let mut settings = test_settings();
    settings.plugins.secret_key = Secret::new("0123456789abcdef0123456789abcdef");
    let (base, state) = spawn_app(pool.clone(), settings).await;
    let env = Env {
        http: common::Http::new(&base),
        pool,
        base,
    };
    let teacher = env.user("teacher@x.edu", Role::Teacher).await;
    let student = env.user("student@x.edu", Role::Student).await;
    let other_student = env.user("other@x.edu", Role::Student).await;
    let admin = env.user("admin@x.edu", Role::Admin).await;
    let (course, module) = env.course(&teacher, &[&student]).await;
    World {
        env,
        state,
        teacher,
        student,
        other_student,
        admin,
        course,
        module,
    }
}

fn doc(text: &str) -> Value {
    json!({"v": 1, "attachments": [], "blocks": [
        {"id": "p1", "type": "paragraph", "content": [{"type": "text", "text": text}]}]})
}

fn quiz_config() -> Value {
    json!({"v": 1, "shuffle_questions": false, "show_correct": false, "questions": [
        {"id": "q1", "type": "number", "points": "1", "prompt": doc("one"),
         "answer": "3", "tolerance": "0"}]})
}

impl World {
    /// A plugin that subscribed to every event.
    async fn plugin(&self, id: &str, subscribes: &[&str], courses: CourseScope) -> Installed {
        let manifest = parse_manifest(
            json!({"id": id, "version": "1", "api": "2", "subscribes": subscribes,
                   "scopes": Scope::ALL.map(Scope::as_str)})
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let key = self.state.plugins.key.as_deref().expect("a plugin key");
        let mut conn = self.state.db.acquire().await.unwrap();
        plugins::install(
            &mut conn,
            key,
            "http://127.0.0.1:9",
            &manifest,
            &Scope::ALL,
            &courses,
        )
        .await
        .unwrap()
    }

    /// What the core does by itself until it has nothing left to do: the outbox is run until empty,
    /// since one handler (a group's members) writes events of its own.
    async fn pump(&self) {
        for _ in 0..5 {
            let done = events::process_once(&self.state.db, &self.state.event_handlers())
                .await
                .expect("the outbox");
            if done == 0 {
                return;
            }
        }
    }

    /// The events owed to a plugin, oldest first: `(type, data, occurred_at)`.
    async fn owed(&self, plugin: &str) -> Vec<(String, Value, chrono::DateTime<chrono::Utc>)> {
        self.pump().await;
        sqlx::query_as(
            "SELECT d.event_type, d.data, d.occurred_at FROM plugins.deliveries d
             JOIN plugins.plugin_installs i ON i.id = d.install_id
             WHERE i.plugin_id = $1 ORDER BY d.id",
        )
        .bind(plugin)
        .fetch_all(&self.env.pool)
        .await
        .unwrap()
    }

    async fn kinds(&self, plugin: &str) -> Vec<String> {
        self.owed(plugin).await.into_iter().map(|e| e.0).collect()
    }

    async fn forget(&self) {
        self.pump().await;
        sqlx::query("DELETE FROM plugins.deliveries")
            .execute(&self.env.pool)
            .await
            .unwrap();
    }

    async fn call(
        &self,
        who: &Account,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> common::Resp {
        self.env.call(method, &who.token, path, body).await
    }

    async fn item(&self, module: Uuid, kind: &str, config: Value, points: &str) -> Uuid {
        let body = json!({"kind": "assignment", "title": "T",
            "assignment": {"type": kind, "config": config, "max_points": points}});
        id_of(
            &self
                .env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/modules/{module}/items"),
                    Some(body),
                    201,
                )
                .await,
        )
    }

    async fn publish(&self, item: Uuid) {
        self.env
            .ok(
                "POST",
                &self.teacher.token,
                &format!("/items/{item}/publish"),
                None,
                200,
            )
            .await;
    }

    async fn patch(&self, item: Uuid, body: Value) {
        self.env
            .ok(
                "PATCH",
                &self.teacher.token,
                &format!("/items/{item}"),
                Some(body),
                200,
            )
            .await;
    }

    async fn take(&self, who: &Account, assignment: Uuid, content: Value) {
        let path = format!("/assignments/{assignment}/submission");
        self.env
            .ok(
                "PUT",
                &who.token,
                &format!("{path}/draft"),
                Some(json!({"content": content})),
                200,
            )
            .await;
        self.env
            .ok("POST", &who.token, &format!("{path}/submit"), None, 201)
            .await;
    }

    async fn group(&self, name: &str) -> Uuid {
        id_of(
            &self
                .env
                .ok(
                    "POST",
                    &self.admin.token,
                    "/groups",
                    Some(json!({"name": name})),
                    201,
                )
                .await,
        )
    }
}

fn data(events: &[(String, Value, chrono::DateTime<chrono::Utc>)], kind: &str) -> Vec<Value> {
    events
        .iter()
        .filter(|e| e.0 == kind)
        .map(|e| e.1.clone())
        .collect()
}

// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_plugin_is_owed_only_the_events_it_subscribed_to_and_each_carries_when_it_happened() {
    db_test(async |pool| {
        let w = world(pool).await;
        w.plugin("everything", &ALL_EVENTS, CourseScope::All).await;
        w.plugin(
            "deadlines",
            &["assignment.deadline_changed"],
            CourseScope::All,
        )
        .await;
        w.plugin("silent", &[], CourseScope::All).await;
        w.forget().await;

        let before = chrono::Utc::now() - chrono::TimeDelta::seconds(5);
        let a = w.item(w.module, "text", json!({}), "10").await;
        w.publish(a).await;
        w.patch(
            a,
            json!({"due_at": "2099-01-01T10:00:00Z", "on_deadline": "keep_draft",
                   "accept_late": false}),
        )
        .await;

        let all = w.owed("everything").await;
        let kinds: Vec<_> = all.iter().map(|e| e.0.as_str()).collect();
        assert_eq!(
            kinds,
            [
                "assignment.created",
                "assignment.updated",
                "assignment.deadline_changed"
            ]
        );
        for (_, payload, at) in &all {
            // Ids only, and the time next to them.
            assert_eq!(payload["course_id"], json!(w.course));
            assert_eq!(payload["assignment_id"], json!(a));
            assert_eq!(payload.as_object().unwrap().len(), 2, "{payload}");
            assert!(*at > before && *at <= chrono::Utc::now(), "{at}");
        }
        assert_eq!(w.kinds("deadlines").await, ["assignment.deadline_changed"]);
        assert!(w.kinds("silent").await.is_empty());
    })
    .await;
}

#[tokio::test]
async fn an_assignment_is_news_when_students_can_see_it_and_when_what_they_see_changes() {
    db_test(async |pool| {
        let w = world(pool).await;
        w.plugin("p", &ALL_EVENTS, CourseScope::All).await;
        w.forget().await;

        // A draft: created and changed in private, nothing is said.
        let draft = w.item(w.module, "text", json!({}), "10").await;
        w.patch(draft, json!({"max_points": "12"})).await;
        assert!(w.kinds("p").await.is_empty());

        // Publishing makes it news, once; publishing it again is not a second creation.
        w.publish(draft).await;
        w.publish(draft).await;
        assert_eq!(w.kinds("p").await, ["assignment.created"]);

        // A published assignment: points are an update; a deadline is an update and a deadline
        // change; the same deadline again is an update and no change; a title edit that students
        // do not see yet is nothing.
        w.forget().await;
        w.patch(draft, json!({"max_points": "11"})).await;
        assert_eq!(w.kinds("p").await, ["assignment.updated"]);
        w.forget().await;
        let due = json!({"due_at": "2099-01-01T10:00:00Z", "on_deadline": "keep_draft",
                         "accept_late": false});
        w.patch(draft, due.clone()).await;
        assert_eq!(
            w.kinds("p").await,
            ["assignment.updated", "assignment.deadline_changed"]
        );
        w.forget().await;
        w.patch(draft, due).await;
        assert_eq!(w.kinds("p").await, ["assignment.updated"]);
        w.forget().await;
        w.patch(draft, json!({"title": "Only the working copy"}))
            .await;
        assert!(w.kinds("p").await.is_empty());
        // Publishing that revision is what students see: an update.
        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/items/{draft}/revision/publish"),
                None,
                200,
            )
            .await;
        assert_eq!(w.kinds("p").await, ["assignment.updated"]);

        // Clearing the deadline is a change as well.
        w.forget().await;
        w.patch(
            draft,
            json!({"due_at": null, "on_deadline": null, "accept_late": null}),
        )
        .await;
        assert_eq!(
            w.kinds("p").await,
            ["assignment.updated", "assignment.deadline_changed"]
        );
    })
    .await;
}

#[tokio::test]
async fn publishing_a_module_announces_its_assignments_and_not_its_lectures() {
    db_test(async |pool| {
        let w = world(pool).await;
        w.plugin("p", &ALL_EVENTS, CourseScope::All).await;
        let module = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{}/modules", w.course),
                    Some(json!({"title": "Draft module"})),
                    201,
                )
                .await,
        );
        let one = w.item(module, "text", json!({}), "10").await;
        let two = w.item(module, "text", json!({}), "5").await;
        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/modules/{module}/items"),
                Some(json!({"kind": "text", "title": "A lecture"})),
                201,
            )
            .await;
        w.forget().await;

        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/modules/{module}/publish"),
                Some(json!({"cascade": true})),
                200,
            )
            .await;
        let events = w.owed("p").await;
        let mut announced: Vec<String> = data(&events, "assignment.created")
            .iter()
            .map(|d| d["assignment_id"].as_str().unwrap().to_owned())
            .collect();
        announced.sort();
        let mut expected = vec![one.to_string(), two.to_string()];
        expected.sort();
        assert_eq!(announced, expected);
        assert_eq!(events.len(), 2, "the lecture says nothing");
    })
    .await;
}

#[tokio::test]
async fn a_quiz_attempt_is_announced_with_its_submission_and_an_essay_is_not_a_quiz() {
    db_test(async |pool| {
        let w = world(pool).await;
        w.plugin("p", &ALL_EVENTS, CourseScope::All).await;
        let quiz = w.item(w.module, "quiz", quiz_config(), "1").await;
        w.publish(quiz).await;
        let essay = w.item(w.module, "text", json!({}), "10").await;
        w.publish(essay).await;
        w.forget().await;

        w.take(&w.student, essay, common::essay("words")).await;
        assert_eq!(w.kinds("p").await, ["submission.submitted"]);
        w.forget().await;

        w.take(&w.student, quiz, json!({"answers": {"q1": "3"}}))
            .await;
        let events = w.owed("p").await;
        let kinds: Vec<_> = events.iter().map(|e| e.0.as_str()).collect();
        assert_eq!(kinds, ["submission.submitted", "attempt.autograded"]);
        let attempt = &data(&events, "attempt.autograded")[0];
        assert_eq!(attempt["assignment_id"], json!(quiz));
        assert_eq!(attempt["student_id"], json!(w.student.id));
        assert_eq!(attempt["course_id"], json!(w.course));
        assert_eq!(
            attempt["submission_id"],
            data(&events, "submission.submitted")[0]["submission_id"]
        );
        // Scores are not in it.
        assert_eq!(attempt.as_object().unwrap().len(), 4);
    })
    .await;
}

#[tokio::test]
async fn the_roster_changes_of_a_course_are_announced_one_person_at_a_time() {
    db_test(async |pool| {
        let w = world(pool).await;
        w.plugin("p", &ALL_EVENTS, CourseScope::All).await;
        w.forget().await;
        let path = |user: Uuid| format!("/courses/{}/members/{user}", w.course);

        // Adding, changing the role of, and removing a member.
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &path(w.other_student.id),
                Some(json!({"role": "student"})),
                200,
            )
            .await;
        let events = w.owed("p").await;
        assert_eq!(
            data(&events, "enrollment.changed"),
            [json!({"course_id": w.course, "user_id": w.other_student.id})]
        );
        // The same role again changes nothing, so it says nothing.
        w.forget().await;
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &path(w.other_student.id),
                Some(json!({"role": "student"})),
                200,
            )
            .await;
        assert!(w.kinds("p").await.is_empty());
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &path(w.other_student.id),
                None,
                204,
            )
            .await;
        assert_eq!(w.kinds("p").await, ["enrollment.changed"]);
    })
    .await;
}

/// The courses an `enrollment.changed` of `user` names, sorted.
fn courses_of(
    events: &[(String, Value, chrono::DateTime<chrono::Utc>)],
    user: Uuid,
) -> Vec<String> {
    let mut courses: Vec<String> = data(events, "enrollment.changed")
        .iter()
        .filter(|d| d["user_id"] == json!(user))
        .map(|d| d["course_id"].as_str().unwrap().to_owned())
        .collect();
    courses.sort();
    courses
}

#[tokio::test]
async fn a_change_of_a_users_status_or_role_is_announced_for_every_roster_they_are_on() {
    db_test(async |pool| {
        let w = world(pool).await;
        w.plugin("p", &ALL_EVENTS, CourseScope::All).await;
        // The student is a member of two courses; another student is on the first only through a
        // group; a second teacher teaches the first.
        let (second, _) = w.env.course(&w.teacher, &[&w.student]).await;
        let group = w.group("7-A").await;
        w.env
            .ok(
                "POST",
                &w.admin.token,
                &format!("/groups/{group}/members"),
                Some(json!({"user_ids": [w.other_student.id]})),
                200,
            )
            .await;
        w.env
            .ok(
                "POST",
                &w.teacher.token,
                &format!("/courses/{}/groups", w.course),
                Some(json!({"group_id": group, "subgroup_id": null})),
                201,
            )
            .await;
        let colleague = w.env.user("colleague@x.edu", Role::Teacher).await;
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/members/{}", w.course, colleague.id),
                Some(json!({"role": "teacher"})),
                200,
            )
            .await;
        let both = {
            let mut both = vec![w.course.to_string(), second.to_string()];
            both.sort();
            both
        };
        let patch = async |user: Uuid, body: Value| {
            w.env
                .ok(
                    "PATCH",
                    &w.admin.token,
                    &format!("/admin/users/{user}"),
                    Some(body),
                    200,
                )
                .await;
        };
        w.forget().await;

        // A new name moves nobody, and neither does saying what is already so.
        patch(w.student.id, json!({"name": "Anna"})).await;
        patch(w.student.id, json!({"status": "active"})).await;
        assert!(w.kinds("p").await.is_empty());

        // A disabled student leaves every roster; an enabled one comes back to each.
        patch(w.student.id, json!({"status": "disabled"})).await;
        assert_eq!(courses_of(&w.owed("p").await, w.student.id), both);
        w.forget().await;
        patch(w.student.id, json!({"status": "active"})).await;
        assert_eq!(courses_of(&w.owed("p").await, w.student.id), both);
        w.forget().await;

        // The same for a student who is on a roster through a group alone.
        patch(w.other_student.id, json!({"status": "disabled"})).await;
        let events = w.owed("p").await;
        assert_eq!(
            courses_of(&events, w.other_student.id),
            [w.course.to_string()]
        );
        // Only people of the change, and ids only.
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.as_object().unwrap().len(), 2);
        w.forget().await;

        // A group brings students only: a student who becomes a teacher leaves it.
        patch(w.other_student.id, json!({"status": "active"})).await;
        w.forget().await;
        patch(
            w.other_student.id,
            json!({"kind": "staff", "roles": [roles::ids::INSTITUTION_TEACHER]}),
        )
        .await;
        assert_eq!(
            courses_of(&w.owed("p").await, w.other_student.id),
            [w.course.to_string()]
        );
        w.forget().await;

        // A teacher who becomes a student stops teaching: the membership that goes is announced once,
        // not twice.
        patch(colleague.id, json!({"kind": "student", "roles": []})).await;
        let events = w.owed("p").await;
        assert_eq!(courses_of(&events, colleague.id), [w.course.to_string()]);
        assert_eq!(events.len(), 1, "{events:?}");
    })
    .await;
}

#[tokio::test]
async fn a_linked_group_announces_its_students_when_linked_unlinked_and_when_it_changes() {
    db_test(async |pool| {
        let w = world(pool).await;
        w.plugin("p", &ALL_EVENTS, CourseScope::All).await;
        let group = w.group("7-A").await;
        let members = format!("/groups/{group}/members");
        w.env
            .ok(
                "POST",
                &w.admin.token,
                &members,
                Some(json!({"user_ids": [w.other_student.id]})),
                200,
            )
            .await;
        w.forget().await;

        // Linking puts the group's students on the roster.
        let link = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{}/groups", w.course),
                    Some(json!({"group_id": group, "subgroup_id": null})),
                    201,
                )
                .await,
        );
        assert_eq!(
            data(&w.owed("p").await, "enrollment.changed"),
            [json!({"course_id": w.course, "user_id": w.other_student.id})]
        );

        // A student who joins the group joins the course: `org` knows the group, `learning`
        // knows the course, and the plugin hears of it as a roster change.
        w.forget().await;
        let newcomer = w.env.user("newcomer@x.edu", Role::Student).await;
        w.env
            .ok(
                "POST",
                &w.admin.token,
                &members,
                Some(json!({"user_ids": [newcomer.id]})),
                200,
            )
            .await;
        let events = w.owed("p").await;
        assert_eq!(
            data(&events, "enrollment.changed"),
            [json!({"course_id": w.course, "user_id": newcomer.id})]
        );
        // The step in between is internal: it is not an event a plugin can ask for.
        assert!(events.iter().all(|e| e.0 != "group.members_changed"));

        // Leaving the group is the same.
        w.forget().await;
        w.env
            .ok(
                "DELETE",
                &w.admin.token,
                &format!("/groups/{group}/members/{}", newcomer.id),
                None,
                204,
            )
            .await;
        assert_eq!(w.kinds("p").await, ["enrollment.changed"]);

        // Unlinking takes the students off the roster.
        w.forget().await;
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{}/groups/{link}", w.course),
                None,
                204,
            )
            .await;
        assert_eq!(
            data(&w.owed("p").await, "enrollment.changed"),
            [json!({"course_id": w.course, "user_id": w.other_student.id})]
        );

        // A group no course uses tells nobody.
        w.forget().await;
        w.env
            .ok(
                "POST",
                &w.admin.token,
                &members,
                Some(json!({"user_ids": [w.student.id]})),
                200,
            )
            .await;
        assert!(w.kinds("p").await.is_empty());
    })
    .await;
}

#[tokio::test]
async fn a_plugin_is_sent_the_events_of_its_courses_and_no_others() {
    db_test(async |pool| {
        let w = world(pool).await;
        let (other_course, other_module) = w.env.course(&w.teacher, &[&w.student]).await;
        w.plugin("here", &ALL_EVENTS, CourseScope::Only(vec![w.course]))
            .await;
        w.plugin("there", &ALL_EVENTS, CourseScope::Only(vec![other_course]))
            .await;
        w.plugin("nowhere", &ALL_EVENTS, CourseScope::Only(Vec::new()))
            .await;
        w.plugin("everywhere", &ALL_EVENTS, CourseScope::All).await;
        w.forget().await;

        let mine = w.item(w.module, "text", json!({}), "10").await;
        let theirs = w.item(other_module, "text", json!({}), "10").await;
        w.publish(mine).await;
        w.publish(theirs).await;

        let about = |events: Vec<(String, Value, chrono::DateTime<chrono::Utc>)>| -> Vec<String> {
            events
                .iter()
                .map(|e| e.1["assignment_id"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(about(w.owed("here").await), [mine.to_string()]);
        assert_eq!(about(w.owed("there").await), [theirs.to_string()]);
        assert!(w.owed("nowhere").await.is_empty());
        assert_eq!(w.owed("everywhere").await.len(), 2);
    })
    .await;
}

// ---------------------------------------------------------------------------------------------
// Announcements (ADR-0076)
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_teacher_publishes_an_announcement_the_course_reads_and_the_plugins_hear_of() {
    db_test(async |pool| {
        let w = world(pool).await;
        w.plugin("p", &ALL_EVENTS, CourseScope::All).await;
        w.forget().await;
        let path = format!("/courses/{}/announcements", w.course);

        // A student cannot write; nothing is sent.
        w.call(
            &w.student,
            "POST",
            &path,
            Some(json!({"title": "Hi", "body": "Hello"})),
        )
        .await
        .problem(403);
        // Invalid text is a 422: blank, too long.
        for (title, body) in [("  ", "x"), ("t", "  "), ("", "x"), ("t", "")] {
            w.call(
                &w.teacher,
                "POST",
                &path,
                Some(json!({"title": title, "body": body})),
            )
            .await
            .problem(422);
        }
        w.call(
            &w.teacher,
            "POST",
            &path,
            Some(json!({"title": "t".repeat(201), "body": "x"})),
        )
        .await
        .problem(422);
        assert!(w.kinds("p").await.is_empty());

        let created = w
            .env
            .ok(
                "POST",
                &w.teacher.token,
                &path,
                Some(json!({"title": "  Exam moved  ", "body": "Friday, room 4"})),
                201,
            )
            .await;
        let id = id_of(&created);
        assert_eq!(created["title"], "Exam moved");
        assert_eq!(created["author_id"], json!(w.teacher.id));
        assert_eq!(
            data(&w.owed("p").await, "announcement.published"),
            [json!({"course_id": w.course, "announcement_id": id})]
        );

        // The course reads it, newest first; a student of another course and a stranger do not.
        let second = id_of(
            &w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &path,
                    Some(json!({"title": "Second", "body": "again"})),
                    201,
                )
                .await,
        );
        let read = w.env.ok("GET", &w.student.token, &path, None, 200).await;
        let ids: Vec<_> = read["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ids, [second.to_string(), id.to_string()]);
        let page = w
            .env
            .ok(
                "GET",
                &w.student.token,
                &format!("{path}?limit=1"),
                None,
                200,
            )
            .await;
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        let next = page["next_cursor"].as_str().unwrap();
        let rest = w
            .env
            .ok(
                "GET",
                &w.student.token,
                &format!("{path}?limit=1&cursor={next}"),
                None,
                200,
            )
            .await;
        assert_eq!(rest["items"][0]["id"], json!(id));
        w.call(&w.other_student, "GET", &path, None)
            .await
            .problem(404);

        // An edit is not news; a student cannot edit or delete; the author can delete.
        w.forget().await;
        let one = format!("/announcements/{id}");
        let edited = w
            .env
            .ok(
                "PATCH",
                &w.teacher.token,
                &one,
                Some(json!({"body": "Friday, room 5"})),
                200,
            )
            .await;
        assert_eq!(edited["body"], "Friday, room 5");
        assert_eq!(edited["title"], "Exam moved");
        assert!(w.kinds("p").await.is_empty());
        w.call(&w.student, "PATCH", &one, Some(json!({"body": "x"})))
            .await
            .problem(403);
        w.call(&w.student, "DELETE", &one, None).await.problem(403);
        w.call(&w.other_student, "PATCH", &one, Some(json!({"body": "x"})))
            .await
            .problem(404);
        w.env.ok("DELETE", &w.teacher.token, &one, None, 204).await;
        w.call(&w.teacher, "DELETE", &one, None).await.problem(404);
    })
    .await;
}

#[tokio::test]
async fn a_plugin_reads_the_announcements_of_the_courses_it_reaches() {
    db_test(async |pool| {
        let w = world(pool).await;
        let (other_course, _) = w.env.course(&w.teacher, &[&w.student]).await;
        let all = w.plugin("all", &[], CourseScope::All).await;
        let only = w
            .plugin("only", &[], CourseScope::Only(vec![w.course]))
            .await;
        let none = {
            let manifest = parse_manifest(
                json!({"id": "bare", "version": "1", "api": "2", "scopes": ["announcements:read"]})
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
            let key = w.state.plugins.key.as_deref().unwrap();
            let mut conn = w.state.db.acquire().await.unwrap();
            plugins::install(
                &mut conn,
                key,
                "http://127.0.0.1:9",
                &manifest,
                &[],
                &CourseScope::All,
            )
            .await
            .unwrap()
        };
        for (course, title) in [(w.course, "Mine"), (other_course, "Theirs")] {
            w.env
                .ok(
                    "POST",
                    &w.teacher.token,
                    &format!("/courses/{course}/announcements"),
                    Some(json!({"title": title, "body": "text"})),
                    201,
                )
                .await;
        }
        let get = async |who: &Installed, query: &str| {
            common::Http::new(&w.env.base)
                .get(&format!("/plugin-api/announcements{query}"))
                .bearer(who.token.expose())
                .send()
                .await
        };
        let titles = |response: &common::Resp| -> Vec<String> {
            response.json()["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a["title"].as_str().unwrap().to_owned())
                .collect()
        };

        let everything = get(&all, "").await;
        assert_eq!(everything.status, 200);
        assert_eq!(everything.header("cache-control"), "no-store");
        assert_eq!(titles(&everything), ["Mine", "Theirs"]);
        assert_eq!(titles(&get(&only, "").await), ["Mine"]);
        assert_eq!(
            titles(&get(&all, &format!("?course_id={other_course}")).await),
            ["Theirs"]
        );
        get(&only, &format!("?course_id={other_course}"))
            .await
            .problem(403);
        get(&all, &format!("?course_id={}", Uuid::now_v7()))
            .await
            .problem(404);
        // Without the scope: 403, whoever it asks for.
        let denied = {
            let manifest = parse_manifest(
                json!({"id": "other", "version": "1", "api": "2", "scopes": ["grades:read"]})
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
            let key = w.state.plugins.key.as_deref().unwrap();
            let mut conn = w.state.db.acquire().await.unwrap();
            plugins::install(
                &mut conn,
                key,
                "http://127.0.0.1:9",
                &manifest,
                &[Scope::GradesRead],
                &CourseScope::All,
            )
            .await
            .unwrap()
        };
        get(&denied, "").await.problem(403);
        get(&none, "").await.problem(403);
        // Paging and catching up.
        let page = get(&all, "?limit=1").await;
        let cursor = page.json()["next_cursor"].as_str().unwrap().to_owned();
        assert_eq!(
            titles(&get(&all, &format!("?limit=1&cursor={cursor}")).await),
            ["Theirs"]
        );
        let since = (chrono::Utc::now() + chrono::TimeDelta::hours(1))
            .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
        assert!(titles(&get(&all, &format!("?updated_since={since}")).await).is_empty());
    })
    .await;
}

// ---------------------------------------------------------------------------------------------
// Course & activity completion events and `GET /plugin-api/courses/{id}/progress` (ADR-0099)
// ---------------------------------------------------------------------------------------------

type WebhookRequest = (axum::http::HeaderMap, Vec<u8>);

#[derive(Clone, Default)]
struct WebhookSink {
    received: Arc<Mutex<Vec<WebhookRequest>>>,
}

impl WebhookSink {
    async fn start() -> (String, Self) {
        let sink = Self::default();
        let app = axum::Router::new()
            .route(
                "/events",
                axum::routing::post(
                    async |axum::extract::State(sink): axum::extract::State<WebhookSink>,
                           headers: axum::http::HeaderMap,
                           body: axum::body::Bytes| {
                        sink.received.lock().unwrap().push((headers, body.to_vec()));
                        axum::http::StatusCode::ACCEPTED
                    },
                ),
            )
            .with_state(sink.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (base, sink)
    }

    fn clear(&self) {
        self.received.lock().unwrap().clear();
    }

    fn take_verified(&self, secret: &str) -> Vec<(String, Value)> {
        let items: Vec<_> = self.received.lock().unwrap().drain(..).collect();
        let now = chrono::Utc::now().timestamp();
        items
            .into_iter()
            .map(|(headers, body)| {
                assert_eq!(
                    headers
                        .get("content-type")
                        .expect("content-type header")
                        .to_str()
                        .unwrap(),
                    "application/json"
                );
                let timestamp: i64 = headers
                    .get("x-vumlo-timestamp")
                    .expect("x-vumlo-timestamp header")
                    .to_str()
                    .unwrap()
                    .parse()
                    .unwrap();
                assert!(
                    (now - timestamp).abs() <= 30,
                    "skewed timestamp {timestamp}"
                );
                let signature = headers
                    .get("x-vumlo-signature")
                    .expect("x-vumlo-signature header")
                    .to_str()
                    .unwrap();
                let expected = plugins::sign(secret, timestamp, &body).unwrap();
                assert_eq!(signature, expected);

                let envelope: Value = serde_json::from_slice(&body).unwrap();
                assert!(envelope["id"].as_str().is_some());
                assert!(envelope["occurred_at"].as_str().is_some());
                let event_type = envelope["type"].as_str().unwrap().to_owned();
                let data = envelope["data"].clone();
                (event_type, data)
            })
            .collect()
    }
}

fn json_keys(value: &Value) -> Vec<String> {
    value
        .as_object()
        .expect("json object")
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

impl World {
    async fn install_plugin(
        &self,
        id: &str,
        base_url: &str,
        subscribes: &[&str],
        granted: &[Scope],
        courses: CourseScope,
    ) -> Installed {
        let manifest = parse_manifest(
            json!({
                "id": id,
                "version": "1",
                "api": "2",
                "subscribes": subscribes,
                "scopes": Scope::ALL.map(Scope::as_str),
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let key = self.state.plugins.key.as_deref().expect("a plugin key");
        let mut conn = self.state.db.acquire().await.unwrap();
        plugins::install(&mut conn, key, base_url, &manifest, granted, &courses)
            .await
            .unwrap()
    }

    async fn deliver_webhooks(&self) {
        self.pump().await;
        let deliverer = self
            .state
            .plugin_deliverer()
            .expect("the deliverer")
            .expect("a plugin key is set");
        while deliverer
            .once(&self.state.db)
            .await
            .expect("webhook delivery")
            > 0
        {}
    }

    async fn delivery_count(&self, event_type: Option<&str>) -> i64 {
        match event_type {
            Some(kind) => sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM plugins.deliveries WHERE event_type = $1",
            )
            .bind(kind)
            .fetch_one(&self.env.pool)
            .await
            .unwrap(),
            None => sqlx::query_scalar::<_, i64>("SELECT count(*) FROM plugins.deliveries")
                .fetch_one(&self.env.pool)
                .await
                .unwrap(),
        }
    }

    async fn delivery_states_for(&self, plugin: &str) -> Vec<(String, Value, bool)> {
        sqlx::query_as(
            "SELECT d.event_type, d.data, d.delivered_at IS NOT NULL
             FROM plugins.deliveries d
             JOIN plugins.plugin_installs i ON i.id = d.install_id
             WHERE i.plugin_id = $1
             ORDER BY d.id",
        )
        .bind(plugin)
        .fetch_all(&self.env.pool)
        .await
        .unwrap()
    }

    async fn outbox_count(&self, kind: &str, unprocessed_only: bool) -> i64 {
        if unprocessed_only {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM events.outbox WHERE type = $1 AND processed_at IS NULL",
            )
            .bind(kind)
            .fetch_one(&self.env.pool)
            .await
            .unwrap()
        } else {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM events.outbox WHERE type = $1")
                .bind(kind)
                .fetch_one(&self.env.pool)
                .await
                .unwrap()
        }
    }

    async fn lecture(&self, module: Uuid, policy: Value, publish: bool) -> Uuid {
        let id = id_of(
            &self
                .env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/modules/{module}/items"),
                    Some(json!({
                        "kind": "text",
                        "title": "Lecture",
                        "body": doc("content"),
                        "completion_policy": policy,
                    })),
                    201,
                )
                .await,
        );
        if publish {
            self.publish(id).await;
        }
        id
    }

    async fn no_submission(
        &self,
        module: Uuid,
        max_points: &str,
        policy: Value,
        publish: bool,
    ) -> Uuid {
        let id = id_of(
            &self
                .env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/modules/{module}/items"),
                    Some(json!({
                        "kind": "assignment",
                        "title": "Assessment",
                        "assignment": {
                            "type": "no_submission",
                            "max_points": max_points,
                        },
                        "completion_policy": policy,
                    })),
                    201,
                )
                .await,
        );
        if publish {
            self.publish(id).await;
        }
        id
    }

    async fn mark_done(&self, who: &Account, item: Uuid) {
        self.env
            .ok(
                "PUT",
                &who.token,
                &format!("/items/{item}/completion"),
                None,
                204,
            )
            .await;
    }

    async fn unmark_done(&self, who: &Account, item: Uuid) {
        self.env
            .ok(
                "DELETE",
                &who.token,
                &format!("/items/{item}/completion"),
                None,
                204,
            )
            .await;
    }

    async fn save_grade(&self, assignment: Uuid, student_id: Uuid, score: Option<&str>) {
        self.env
            .ok(
                "PUT",
                &self.teacher.token,
                &format!("/assignments/{assignment}/grades/{student_id}"),
                Some(json!({"score": score, "feedback": null})),
                200,
            )
            .await;
    }

    async fn publish_grade_for(&self, assignment: Uuid, student_id: Uuid) {
        self.env
            .ok(
                "POST",
                &self.teacher.token,
                &format!("/assignments/{assignment}/grades/publish"),
                Some(json!({"students": [student_id]})),
                200,
            )
            .await;
    }

    async fn plugin_get(&self, plugin: &Installed, path: &str) -> common::Resp {
        common::Http::new(&self.env.base)
            .get(&format!("/plugin-api{path}"))
            .bearer(plugin.token.expose())
            .send()
            .await
    }

    async fn list_final_periods(&self, course: Uuid) -> Vec<Value> {
        self.env
            .ok(
                "GET",
                &self.teacher.token,
                &format!("/courses/{course}/final-grades/periods"),
                None,
                200,
            )
            .await
            .as_array()
            .expect("periods array")
            .clone()
    }

    async fn create_final_period(&self, course: Uuid, title: &str) -> Uuid {
        id_of(
            &self
                .env
                .ok(
                    "POST",
                    &self.teacher.token,
                    &format!("/courses/{course}/final-grades/periods"),
                    Some(json!({
                        "title": title,
                        "source": "whole_course",
                    })),
                    201,
                )
                .await,
        )
    }

    async fn save_final_grade(&self, course: Uuid, period: Uuid, student_id: Uuid, body: Value) {
        self.env
            .ok(
                "PUT",
                &self.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{period}/students/{student_id}"),
                Some(body),
                200,
            )
            .await;
    }

    async fn publish_final_grades(
        &self,
        course: Uuid,
        period: Uuid,
        student_ids: Option<Vec<Uuid>>,
    ) {
        let body = match student_ids {
            Some(ids) => json!({"student_ids": ids}),
            None => json!({}),
        };
        self.env
            .ok(
                "POST",
                &self.teacher.token,
                &format!("/courses/{course}/final-grades/periods/{period}/publish"),
                Some(body),
                200,
            )
            .await;
    }
}

#[tokio::test]
async fn activity_and_course_completed_deliver_signed_ids_only_webhooks_scoped_by_course_grant() {
    db_test(async |pool| {
        let w = world(pool).await;
        let (course_b, module_b) = w.env.course(&w.teacher, &[&w.student]).await;
        let lec_a = w.lecture(w.module, json!({"kind": "marked"}), true).await;
        let lec_b = w.lecture(module_b, json!({"kind": "marked"}), true).await;
        w.forget().await;

        let (url_only_a, sink_only_a) = WebhookSink::start().await;
        let (url_all, sink_all) = WebhookSink::start().await;
        let only_a = w
            .install_plugin(
                "only-a",
                &url_only_a,
                &["activity.completed", "course.completed"],
                &Scope::ALL,
                CourseScope::Only(vec![w.course]),
            )
            .await;
        let all = w
            .install_plugin(
                "all-courses",
                &url_all,
                &["activity.completed", "course.completed"],
                &Scope::ALL,
                CourseScope::All,
            )
            .await;
        w.install_plugin(
            "none",
            "http://127.0.0.1:9",
            &["activity.completed", "course.completed"],
            &Scope::ALL,
            CourseScope::Only(Vec::new()),
        )
        .await;

        // Completing the sole item in course_a and course_b triggers activity + course webhooks.
        w.mark_done(&w.student, lec_a).await;
        w.deliver_webhooks().await;
        w.mark_done(&w.student, lec_b).await;
        w.deliver_webhooks().await;

        let received_only_a = sink_only_a.take_verified(&only_a.secret);
        assert_eq!(
            received_only_a,
            vec![
                (
                    "activity.completed".to_owned(),
                    json!({"course_id": w.course, "item_id": lec_a, "student_id": w.student.id}),
                ),
                (
                    "course.completed".to_owned(),
                    json!({"course_id": w.course, "student_id": w.student.id}),
                ),
            ]
        );
        assert_eq!(
            json_keys(&received_only_a[0].1),
            ["course_id", "item_id", "student_id"]
        );
        assert_eq!(
            json_keys(&received_only_a[1].1),
            ["course_id", "student_id"]
        );

        let received_all = sink_all.take_verified(&all.secret);
        assert_eq!(
            received_all,
            vec![
                (
                    "activity.completed".to_owned(),
                    json!({"course_id": w.course, "item_id": lec_a, "student_id": w.student.id}),
                ),
                (
                    "course.completed".to_owned(),
                    json!({"course_id": w.course, "student_id": w.student.id}),
                ),
                (
                    "activity.completed".to_owned(),
                    json!({"course_id": course_b, "item_id": lec_b, "student_id": w.student.id}),
                ),
                (
                    "course.completed".to_owned(),
                    json!({"course_id": course_b, "student_id": w.student.id}),
                ),
            ]
        );
        for (kind, payload) in &received_all {
            if kind == "activity.completed" {
                assert_eq!(json_keys(payload), ["course_id", "item_id", "student_id"]);
            } else {
                assert_eq!(json_keys(payload), ["course_id", "student_id"]);
            }
        }

        // Verify persisted deliveries are marked delivered and empty-grant plugins owe nothing.
        let db_only_a = w.delivery_states_for("only-a").await;
        assert_eq!(db_only_a.len(), 2);
        assert!(db_only_a.iter().all(|(_, _, delivered)| *delivered));
        let db_all = w.delivery_states_for("all-courses").await;
        assert_eq!(db_all.len(), 4);
        assert!(db_all.iter().all(|(_, _, delivered)| *delivered));
        assert!(w.delivery_states_for("none").await.is_empty());

        // Emit-once: unmarking and re-marking lec_a sends no duplicate webhooks.
        w.unmark_done(&w.student, lec_a).await;
        w.mark_done(&w.student, lec_a).await;
        w.deliver_webhooks().await;
        assert!(sink_only_a.take_verified(&only_a.secret).is_empty());
        assert!(sink_all.take_verified(&all.secret).is_empty());
    })
    .await;
}

#[tokio::test]
async fn course_progress_recheck_is_rejected_by_manifests_and_never_delivered_to_plugins() {
    db_test(async |pool| {
        let w = world(pool).await;

        let err = parse_manifest(
            json!({
                "id": "bad-recheck",
                "version": "1",
                "api": "2",
                "subscribes": ["course.progress_recheck"],
                "scopes": ["progress:read"],
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap_err();
        assert!(matches!(err, plugins::PluginsError::Manifest(_)), "{err}");
        assert!(err.to_string().contains("course.progress_recheck"), "{err}");

        let (url, sink) = WebhookSink::start().await;
        let watcher = w
            .install_plugin(
                "watcher",
                &url,
                &["activity.completed", "course.completed"],
                &Scope::ALL,
                CourseScope::All,
            )
            .await;

        let lec_1 = w.lecture(w.module, json!({"kind": "marked"}), true).await;
        let lec_2 = w.lecture(w.module, json!({"kind": "marked"}), true).await;
        let lec_extra = w.lecture(w.module, json!({"kind": "marked"}), true).await;
        w.forget().await;
        sink.clear();

        // Triggering course.progress_recheck without any newly completed state creates 0 deliveries.
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/items/{lec_extra}"),
                None,
                204,
            )
            .await;
        assert_eq!(w.outbox_count("course.progress_recheck", true).await, 1);
        assert_eq!(w.delivery_count(None).await, 0);

        w.deliver_webhooks().await;
        assert_eq!(w.outbox_count("course.progress_recheck", true).await, 0);
        assert_eq!(w.delivery_count(None).await, 0);
        assert!(sink.take_verified(&watcher.secret).is_empty());

        // Student completes lec_1 (not course yet because lec_2 remains).
        w.mark_done(&w.student, lec_1).await;
        w.deliver_webhooks().await;
        assert_eq!(
            sink.take_verified(&watcher.secret),
            [(
                "activity.completed".to_owned(),
                json!({"course_id": w.course, "item_id": lec_1, "student_id": w.student.id}),
            )]
        );
        w.forget().await;

        // Deleting lec_2 emits course.progress_recheck; processing it creates 0 plugin deliveries
        // for `course.progress_recheck`, and only emits `course.completed` for delivery.
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/items/{lec_2}"),
                None,
                204,
            )
            .await;
        assert_eq!(w.outbox_count("course.progress_recheck", true).await, 1);
        assert_eq!(w.delivery_count(None).await, 0);

        // First outbox step processes `course.progress_recheck` alone.
        assert_eq!(
            events::process_once(&w.state.db, &w.state.event_handlers())
                .await
                .unwrap(),
            1
        );
        assert_eq!(w.outbox_count("course.progress_recheck", true).await, 0);
        assert_eq!(
            w.delivery_count(None).await,
            0,
            "processing course.progress_recheck must not create plugin deliveries"
        );

        w.deliver_webhooks().await;
        assert_eq!(
            sink.take_verified(&watcher.secret),
            [(
                "course.completed".to_owned(),
                json!({"course_id": w.course, "student_id": w.student.id}),
            )]
        );
        assert_eq!(w.delivery_count(Some("course.progress_recheck")).await, 0);
    })
    .await;
}

#[tokio::test]
async fn plugin_course_progress_enforces_scope_course_grant_auth_and_not_found() {
    db_test(async |pool| {
        let w = world(pool).await;
        let (course_b, _) = w.env.course(&w.teacher, &[&w.student]).await;

        let grades_only = w
            .install_plugin(
                "grades-only",
                "http://127.0.0.1:9",
                &[],
                &[Scope::GradesRead],
                CourseScope::All,
            )
            .await;
        let only_a = w
            .install_plugin(
                "only-a",
                "http://127.0.0.1:9",
                &[],
                &[Scope::ProgressRead],
                CourseScope::Only(vec![w.course]),
            )
            .await;
        let none = w
            .install_plugin(
                "none",
                "http://127.0.0.1:9",
                &[],
                &[Scope::ProgressRead],
                CourseScope::Only(Vec::new()),
            )
            .await;
        let all = w
            .install_plugin(
                "all",
                "http://127.0.0.1:9",
                &[],
                &[Scope::ProgressRead],
                CourseScope::All,
            )
            .await;

        let unknown = Uuid::now_v7();
        let path_a = format!("/courses/{}/progress", w.course);
        let path_b = format!("/courses/{course_b}/progress");
        let path_unknown = format!("/courses/{unknown}/progress");

        // Holding grades:read + CourseScope::All without progress:read is always 403.
        for path in [&path_a, &path_b, &path_unknown] {
            w.plugin_get(&grades_only, path).await.problem(403);
        }

        // CourseScope::Only([course_a]): 200 for course_a, 403 for course_b and unknown (no leak).
        assert_eq!(w.plugin_get(&only_a, &path_a).await.status, 200);
        w.plugin_get(&only_a, &path_b).await.problem(403);
        w.plugin_get(&only_a, &path_unknown).await.problem(403);

        // CourseScope::Only([]): 403 even on course_a.
        w.plugin_get(&none, &path_a).await.problem(403);

        // CourseScope::All: 200 on real courses, 404 on unknown course.
        assert_eq!(w.plugin_get(&all, &path_a).await.status, 200);
        assert_eq!(w.plugin_get(&all, &path_b).await.status, 200);
        w.plugin_get(&all, &path_unknown).await.problem(404);

        // User bearer tokens, console session, missing token, and bad token are denied (401/403).
        common::Http::new(&w.env.base)
            .get(&format!("/plugin-api{path_a}"))
            .send()
            .await
            .problem(401);
        for user_token in [&w.teacher.token, &w.student.token, &w.admin.token] {
            let resp = common::Http::new(&w.env.base)
                .get(&format!("/plugin-api{path_a}"))
                .bearer(user_token)
                .send()
                .await;
            assert!(
                matches!(resp.status, 401 | 403),
                "user token must not access plugin progress endpoint: {}",
                resp.status
            );
        }
    })
    .await;
}

#[tokio::test]
async fn plugin_course_progress_paginates_excludes_non_students_drafts_and_off() {
    db_test(async |pool| {
        let w = world(pool).await;
        let s3 = w.env.user("s3@x.edu", Role::Student).await;
        let assistant = w.env.user("assistant@x.edu", Role::Student).await;
        let former = w.env.user("former@x.edu", Role::Student).await;
        let disabled = w.env.user("disabled@x.edu", Role::Student).await;

        for (user, role) in [
            (&w.other_student, "student"),
            (&s3, "student"),
            (&assistant, "assistant"),
            (&former, "student"),
            (&disabled, "student"),
        ] {
            w.env
                .ok(
                    "PUT",
                    &w.teacher.token,
                    &format!("/courses/{}/members/{}", w.course, user.id),
                    Some(json!({"role": role})),
                    200,
                )
                .await;
        }

        // Configure `all_tracked_and_pass_mark` with pass_mark = 60.
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/gradebook/settings", w.course),
                Some(json!({"target": "100", "pass_mark": "60", "layout": "course"})),
                200,
            )
            .await;
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/completion-settings", w.course),
                Some(json!({"mode": "all_tracked_and_pass_mark"})),
                200,
            )
            .await;

        let marked_lec = w.lecture(w.module, json!({"kind": "marked"}), true).await;
        let graded_assign = w
            .no_submission(w.module, "50", json!({"kind": "graded"}), true)
            .await;
        let score_assign = w
            .no_submission(
                w.module,
                "50",
                json!({"kind": "score_at_least", "points": "30"}),
                true,
            )
            .await;

        // Former and disabled students complete the lecture before removal/disabling.
        w.mark_done(&former, marked_lec).await;
        w.mark_done(&disabled, marked_lec).await;
        w.env
            .ok(
                "DELETE",
                &w.teacher.token,
                &format!("/courses/{}/members/{}", w.course, former.id),
                None,
                204,
            )
            .await;
        w.env
            .ok(
                "PATCH",
                &w.admin.token,
                &format!("/admin/users/{}", disabled.id),
                Some(json!({"status": "disabled"})),
                200,
            )
            .await;
        w.pump().await;

        let (url, sink) = WebhookSink::start().await;
        let reader = w
            .install_plugin(
                "reader",
                &url,
                &["activity.completed", "course.completed"],
                &[Scope::ProgressRead],
                CourseScope::All,
            )
            .await;

        // s1 (w.student): all 3 items complete, published total 70 >= 60 -> course_completed = true.
        w.mark_done(&w.student, marked_lec).await;
        w.save_grade(graded_assign, w.student.id, Some("30")).await;
        w.publish_grade_for(graded_assign, w.student.id).await;
        w.save_grade(score_assign, w.student.id, Some("40")).await;
        w.publish_grade_for(score_assign, w.student.id).await;

        // s2 (w.other_student): only draft grades on graded + score_at_least -> completed_count = 0.
        w.save_grade(graded_assign, w.other_student.id, Some("45"))
            .await;
        w.save_grade(score_assign, w.other_student.id, Some("47"))
            .await;

        // s3: 3/3 items complete via published grades (25 + 30 = 55 < 60), plus unpublished draft 49
        // that would push total above 60 if leaked -> course_completed must remain false.
        w.mark_done(&s3, marked_lec).await;
        w.save_grade(graded_assign, s3.id, Some("25")).await;
        w.publish_grade_for(graded_assign, s3.id).await;
        w.save_grade(score_assign, s3.id, Some("30")).await;
        w.publish_grade_for(score_assign, s3.id).await;
        w.save_grade(graded_assign, s3.id, Some("49")).await;

        // Draft grades never emit activity.completed or course.completed webhooks.
        w.deliver_webhooks().await;
        let webhooks = sink.take_verified(&reader.secret);
        assert!(
            webhooks
                .iter()
                .all(|(_, data)| data["student_id"] != json!(w.other_student.id)),
            "draft grades must not emit completion events: {webhooks:?}"
        );
        let course_completed_for: Vec<Uuid> = webhooks
            .iter()
            .filter(|(kind, _)| kind == "course.completed")
            .map(|(_, data)| Uuid::parse_str(data["student_id"].as_str().unwrap()).unwrap())
            .collect();
        assert_eq!(course_completed_for, vec![w.student.id]);

        // Paginate with limit=1 across the 3 active students; verify no-store, ordering, and shape.
        let mut cursor: Option<String> = None;
        let mut pages = Vec::new();
        for page_idx in 0..3 {
            let query = match &cursor {
                Some(c) => format!("/courses/{}/progress?limit=1&cursor={c}", w.course),
                None => format!("/courses/{}/progress?limit=1", w.course),
            };
            let resp = w.plugin_get(&reader, &query).await;
            assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(&resp.body));
            assert_eq!(resp.header("cache-control"), "no-store");
            let body_text = String::from_utf8_lossy(&resp.body);
            assert!(
                !body_text.contains("@x.edu")
                    && !body_text.contains("Test")
                    && !body_text.contains("User"),
                "PII leaked into plugin progress response: {body_text}"
            );

            let body = resp.json();
            assert_eq!(json_keys(&body), ["items", "next_cursor"]);
            let items = body["items"].as_array().unwrap();
            assert_eq!(items.len(), 1, "page {page_idx}: {body}");
            assert_eq!(
                json_keys(&items[0]),
                [
                    "completed_at",
                    "completed_count",
                    "course_completed",
                    "student_id",
                    "total_count",
                ]
            );
            pages.push(items[0].clone());
            cursor = body["next_cursor"].as_str().map(str::to_owned);
            if page_idx < 2 {
                assert!(cursor.is_some(), "expected next_cursor on page {page_idx}");
            } else {
                assert!(cursor.is_none(), "expected null next_cursor on final page");
            }
        }

        let got_ids: Vec<Uuid> = pages
            .iter()
            .map(|item| Uuid::parse_str(item["student_id"].as_str().unwrap()).unwrap())
            .collect();
        let mut expected_ids = vec![w.student.id, w.other_student.id, s3.id];
        expected_ids.sort();
        assert_eq!(got_ids, expected_ids);

        let by_student = |id: Uuid| -> &Value {
            pages
                .iter()
                .find(|row| row["student_id"] == json!(id))
                .expect("student row")
        };
        let row_s1 = by_student(w.student.id);
        assert_eq!(row_s1["completed_count"], 3);
        assert_eq!(row_s1["total_count"], 3);
        assert_eq!(row_s1["course_completed"], true);
        assert!(row_s1["completed_at"].is_string());

        let row_s2 = by_student(w.other_student.id);
        assert_eq!(row_s2["completed_count"], 0);
        assert_eq!(row_s2["total_count"], 3);
        assert_eq!(row_s2["course_completed"], false);
        assert_eq!(row_s2["completed_at"], Value::Null);

        let row_s3 = by_student(s3.id);
        assert_eq!(row_s3["completed_count"], 3);
        assert_eq!(row_s3["total_count"], 3);
        assert_eq!(row_s3["course_completed"], false);
        assert_eq!(row_s3["completed_at"], Value::Null);

        // Query validation checks.
        for bad in [
            format!("/courses/{}/progress?cursor=bad-cursor", w.course),
            format!("/courses/{}/progress?limit=0", w.course),
            format!("/courses/{}/progress?limit=101", w.course),
        ] {
            w.plugin_get(&reader, &bad).await.problem(422);
        }

        // Switching to `mode == "off"` returns 0/0, false, null for every active student.
        w.env
            .ok(
                "PUT",
                &w.teacher.token,
                &format!("/courses/{}/completion-settings", w.course),
                Some(json!({"mode": "off"})),
                200,
            )
            .await;
        w.deliver_webhooks().await;
        assert!(sink.take_verified(&reader.secret).is_empty());

        let off_resp = w
            .plugin_get(&reader, &format!("/courses/{}/progress", w.course))
            .await;
        assert_eq!(off_resp.status, 200);
        assert_eq!(off_resp.header("cache-control"), "no-store");
        let off_body = off_resp.json();
        assert_eq!(off_body["next_cursor"], Value::Null);
        let off_items = off_body["items"].as_array().unwrap();
        let off_ids: Vec<Uuid> = off_items
            .iter()
            .map(|item| Uuid::parse_str(item["student_id"].as_str().unwrap()).unwrap())
            .collect();
        assert_eq!(off_ids, expected_ids);
        for item in off_items {
            assert_eq!(item["completed_count"], 0);
            assert_eq!(item["total_count"], 0);
            assert_eq!(item["course_completed"], false);
            assert_eq!(item["completed_at"], Value::Null);
        }
    })
    .await;
}

#[tokio::test]
async fn final_grade_published_delivers_signed_ids_only_webhooks_and_ignores_drafts_and_retractions()
 {
    db_test(async |pool| {
        let w = world(pool).await;
        let (course_b, _) = w.env.course(&w.teacher, &[&w.student]).await;
        let periods_a = w.list_final_periods(w.course).await;
        let period_a = Uuid::parse_str(periods_a[0]["id"].as_str().unwrap()).unwrap();
        let periods_b = w.list_final_periods(course_b).await;
        let period_b = Uuid::parse_str(periods_b[0]["id"].as_str().unwrap()).unwrap();
        w.forget().await;

        let (url_only_a, sink_only_a) = WebhookSink::start().await;
        let (url_all, sink_all) = WebhookSink::start().await;
        let (url_unsub, sink_unsub) = WebhookSink::start().await;
        let only_a = w
            .install_plugin(
                "fg-only-a",
                &url_only_a,
                &["final_grade.published"],
                &Scope::ALL,
                CourseScope::Only(vec![w.course]),
            )
            .await;
        let all = w
            .install_plugin(
                "fg-all-courses",
                &url_all,
                &["final_grade.published"],
                &Scope::ALL,
                CourseScope::All,
            )
            .await;
        let unsubscribed = w
            .install_plugin(
                "fg-unsubscribed",
                &url_unsub,
                &["grade.published"],
                &Scope::ALL,
                CourseScope::All,
            )
            .await;
        w.install_plugin(
            "fg-none",
            "http://127.0.0.1:9",
            &["final_grade.published"],
            &Scope::ALL,
            CourseScope::Only(Vec::new()),
        )
        .await;

        // Saving draft final grades (score or status) emits NO outbox events and NO webhooks.
        w.save_final_grade(
            w.course,
            period_a,
            w.student.id,
            json!({"score": "92.50", "comment": "Draft only"}),
        )
        .await;
        w.save_final_grade(
            course_b,
            period_b,
            w.student.id,
            json!({"status": "exempt", "comment": "Draft status"}),
        )
        .await;
        assert_eq!(w.outbox_count("final_grade.published", false).await, 0);
        w.deliver_webhooks().await;
        assert!(sink_only_a.take_verified(&only_a.secret).is_empty());
        assert!(sink_all.take_verified(&all.secret).is_empty());
        assert!(sink_unsub.take_verified(&unsubscribed.secret).is_empty());

        // Publishing course_a and course_b delivers signed ids-only webhooks scoped by course grant.
        w.publish_final_grades(w.course, period_a, Some(vec![w.student.id]))
            .await;
        w.deliver_webhooks().await;
        w.publish_final_grades(course_b, period_b, Some(vec![w.student.id]))
            .await;
        w.deliver_webhooks().await;

        let received_only_a = sink_only_a.take_verified(&only_a.secret);
        assert_eq!(
            received_only_a,
            vec![(
                "final_grade.published".to_owned(),
                json!({"course_id": w.course, "period_id": period_a, "student_id": w.student.id}),
            )]
        );
        assert_eq!(
            json_keys(&received_only_a[0].1),
            ["course_id", "period_id", "student_id"]
        );

        let received_all = sink_all.take_verified(&all.secret);
        assert_eq!(
            received_all,
            vec![
                (
                    "final_grade.published".to_owned(),
                    json!({"course_id": w.course, "period_id": period_a, "student_id": w.student.id}),
                ),
                (
                    "final_grade.published".to_owned(),
                    json!({"course_id": course_b, "period_id": period_b, "student_id": w.student.id}),
                ),
            ]
        );
        for (_, payload) in &received_all {
            assert_eq!(
                json_keys(payload),
                ["course_id", "period_id", "student_id"]
            );
        }
        assert!(sink_unsub.take_verified(&unsubscribed.secret).is_empty());

        let db_only_a = w.delivery_states_for("fg-only-a").await;
        assert_eq!(db_only_a.len(), 1);
        assert!(db_only_a.iter().all(|(_, _, delivered)| *delivered));
        let db_all = w.delivery_states_for("fg-all-courses").await;
        assert_eq!(db_all.len(), 2);
        assert!(db_all.iter().all(|(_, _, delivered)| *delivered));
        assert!(w.delivery_states_for("fg-none").await.is_empty());
        assert!(w.delivery_states_for("fg-unsubscribed").await.is_empty());

        // Retracting a published final grade emits NO final_grade.published event and NO webhook.
        let outbox_before_retract = w.outbox_count("final_grade.published", false).await;
        w.save_final_grade(
            w.course,
            period_a,
            w.student.id,
            json!({"score": null, "status": null, "comment": null}),
        )
        .await;
        w.publish_final_grades(w.course, period_a, Some(vec![w.student.id]))
            .await;
        w.deliver_webhooks().await;
        assert_eq!(
            w.outbox_count("final_grade.published", false).await,
            outbox_before_retract,
            "retracting a final grade must not emit final_grade.published"
        );
        assert!(sink_only_a.take_verified(&only_a.secret).is_empty());
        assert!(sink_all.take_verified(&all.secret).is_empty());

        // Re-publishing with no draft changes also emits nothing.
        w.publish_final_grades(w.course, period_a, None).await;
        w.deliver_webhooks().await;
        assert_eq!(
            w.outbox_count("final_grade.published", false).await,
            outbox_before_retract
        );
        assert!(sink_only_a.take_verified(&only_a.secret).is_empty());
        assert!(sink_all.take_verified(&all.secret).is_empty());
    })
    .await;
}

#[tokio::test]
async fn plugin_course_final_grades_enforces_scope_course_grant_auth_and_not_found() {
    db_test(async |pool| {
        let w = world(pool).await;
        let (course_b, _) = w.env.course(&w.teacher, &[&w.student]).await;

        let spec = w.env.http.get("/openapi.json").send().await.json();
        assert!(
            spec["paths"]["/api/v1/plugin-api/courses/{id}/final-grades"]["get"].is_object(),
            "missing GET /api/v1/plugin-api/courses/{{id}}/final-grades in OpenAPI"
        );
        for schema in [
            "PluginFinalGrade",
            "FinalStatusDto",
            "Page_PluginFinalGrade",
        ] {
            assert!(
                spec["components"]["schemas"][schema].is_object(),
                "missing {schema} in OpenAPI"
            );
        }

        let grades_only = w
            .install_plugin(
                "fg-grades-only",
                "http://127.0.0.1:9",
                &[],
                &[Scope::GradesRead],
                CourseScope::All,
            )
            .await;
        let only_a = w
            .install_plugin(
                "fg-only-a",
                "http://127.0.0.1:9",
                &[],
                &[Scope::FinalGradesRead],
                CourseScope::Only(vec![w.course]),
            )
            .await;
        let none = w
            .install_plugin(
                "fg-none",
                "http://127.0.0.1:9",
                &[],
                &[Scope::FinalGradesRead],
                CourseScope::Only(Vec::new()),
            )
            .await;
        let all = w
            .install_plugin(
                "fg-all",
                "http://127.0.0.1:9",
                &[],
                &[Scope::FinalGradesRead],
                CourseScope::All,
            )
            .await;

        let unknown = Uuid::now_v7();
        let path_a = format!("/courses/{}/final-grades", w.course);
        let path_b = format!("/courses/{course_b}/final-grades");
        let path_unknown = format!("/courses/{unknown}/final-grades");

        // Holding grades:read + CourseScope::All without final_grades:read is always 403.
        for path in [&path_a, &path_b, &path_unknown] {
            w.plugin_get(&grades_only, path).await.problem(403);
        }

        // CourseScope::Only([course_a]): 200 for course_a, 403 for course_b and unknown (no leak).
        assert_eq!(w.plugin_get(&only_a, &path_a).await.status, 200);
        w.plugin_get(&only_a, &path_b).await.problem(403);
        w.plugin_get(&only_a, &path_unknown).await.problem(403);

        // CourseScope::Only([]): 403 even on course_a.
        w.plugin_get(&none, &path_a).await.problem(403);

        // CourseScope::All: 200 on real courses, 404 on unknown course.
        assert_eq!(w.plugin_get(&all, &path_a).await.status, 200);
        assert_eq!(w.plugin_get(&all, &path_b).await.status, 200);
        w.plugin_get(&all, &path_unknown).await.problem(404);

        // Missing token and human user tokens are denied (401/403).
        common::Http::new(&w.env.base)
            .get(&format!("/plugin-api{path_a}"))
            .send()
            .await
            .problem(401);
        for user_token in [&w.teacher.token, &w.student.token, &w.admin.token] {
            let resp = common::Http::new(&w.env.base)
                .get(&format!("/plugin-api{path_a}"))
                .bearer(user_token)
                .send()
                .await;
            assert!(
                matches!(resp.status, 401 | 403),
                "user token must not access plugin final-grades endpoint: {}",
                resp.status
            );
        }
    })
    .await;
}

#[tokio::test]
async fn plugin_course_final_grades_excludes_drafts_and_retracted_paginates_filters_updated_since_and_has_no_pii()
 {
    db_test(async |pool| {
        let w = world(pool).await;
        let s3 = w.env.user("fg-s3@x.edu", Role::Student).await;
        for user in [&w.other_student, &s3] {
            w.env
                .ok(
                    "PUT",
                    &w.teacher.token,
                    &format!("/courses/{}/members/{}", w.course, user.id),
                    Some(json!({"role": "student"})),
                    200,
                )
                .await;
        }

        let periods = w.list_final_periods(w.course).await;
        let period_1 = Uuid::parse_str(periods[0]["id"].as_str().unwrap()).unwrap();
        let period_2 = w.create_final_period(w.course, "Resit").await;

        let reader = w
            .install_plugin(
                "fg-reader",
                "http://127.0.0.1:9",
                &[],
                &[Scope::FinalGradesRead],
                CourseScope::All,
            )
            .await;

        // Draft-only row for other_student in period_1 must never appear.
        w.save_final_grade(
            w.course,
            period_1,
            w.other_student.id,
            json!({"score": "77.00", "comment": "Private draft"}),
        )
        .await;

        // Publish batch 1: student in period_1, then save a newer unpublished draft that must not leak.
        w.save_final_grade(
            w.course,
            period_1,
            w.student.id,
            json!({"score": "91.50", "comment": "Published remark"}),
        )
        .await;
        w.publish_final_grades(w.course, period_1, Some(vec![w.student.id]))
            .await;
        w.save_final_grade(
            w.course,
            period_1,
            w.student.id,
            json!({"score": "99.00", "comment": "Newer draft remark"}),
        )
        .await;

        // Publish and retract a grade for other_student in period_2: retracted rows must be excluded.
        w.save_final_grade(
            w.course,
            period_2,
            w.other_student.id,
            json!({"score": "65.00", "comment": "Temporary"}),
        )
        .await;
        w.publish_final_grades(w.course, period_2, Some(vec![w.other_student.id]))
            .await;
        w.save_final_grade(
            w.course,
            period_2,
            w.other_student.id,
            json!({"score": null, "status": null, "comment": null}),
        )
        .await;
        w.publish_final_grades(w.course, period_2, Some(vec![w.other_student.id]))
            .await;

        // Publish batch 2: s3 in period_1 (numeric).
        w.save_final_grade(
            w.course,
            period_1,
            s3.id,
            json!({"score": "84.25", "comment": null}),
        )
        .await;
        w.publish_final_grades(w.course, period_1, Some(vec![s3.id]))
            .await;

        // Publish batch 3: s3 in period_2 (status + comment).
        w.save_final_grade(
            w.course,
            period_2,
            s3.id,
            json!({"status": "exempt", "comment": "Olympiad winner"}),
        )
        .await;
        w.publish_final_grades(w.course, period_2, Some(vec![s3.id]))
            .await;

        // Cursor-paginate with limit=1 across all 3 published items; check no-store, shape, and zero PII.
        let mut cursor: Option<String> = None;
        let mut pages = Vec::new();
        for page_idx in 0..3 {
            let query = match &cursor {
                Some(c) => format!("/courses/{}/final-grades?limit=1&cursor={c}", w.course),
                None => format!("/courses/{}/final-grades?limit=1", w.course),
            };
            let resp = w.plugin_get(&reader, &query).await;
            assert_eq!(resp.status, 200, "{}", String::from_utf8_lossy(&resp.body));
            assert_eq!(resp.header("cache-control"), "no-store");
            let body_text = String::from_utf8_lossy(&resp.body);
            assert!(
                !body_text.contains("@x.edu")
                    && !body_text.contains("Test")
                    && !body_text.contains("User")
                    && !body_text.contains("Private draft")
                    && !body_text.contains("Newer draft remark")
                    && !body_text.contains("99.00")
                    && !body_text.contains("Temporary"),
                "draft, retracted, or PII leaked into plugin final-grades response: {body_text}"
            );

            let body = resp.json();
            assert_eq!(json_keys(&body), ["items", "next_cursor"]);
            let items = body["items"].as_array().unwrap();
            assert_eq!(items.len(), 1, "page {page_idx}: {body}");
            assert_eq!(
                json_keys(&items[0]),
                [
                    "comment",
                    "period_id",
                    "period_title",
                    "published_at",
                    "score",
                    "status",
                    "student_id",
                ]
            );
            pages.push(items[0].clone());
            cursor = body["next_cursor"].as_str().map(str::to_owned);
            if page_idx < 2 {
                assert!(cursor.is_some(), "expected next_cursor on page {page_idx}");
            } else {
                assert!(cursor.is_none(), "expected null next_cursor on final page");
            }
        }

        // Verify exact published values for each of the 3 rows in published_at order.
        assert_eq!(pages[0]["period_id"], json!(period_1));
        assert_eq!(pages[0]["period_title"], "Final");
        assert_eq!(pages[0]["student_id"], json!(w.student.id));
        assert_eq!(pages[0]["score"], "91.50");
        assert_eq!(pages[0]["status"], Value::Null);
        assert_eq!(pages[0]["comment"], "Published remark");

        assert_eq!(pages[1]["period_id"], json!(period_1));
        assert_eq!(pages[1]["period_title"], "Final");
        assert_eq!(pages[1]["student_id"], json!(s3.id));
        assert_eq!(pages[1]["score"], "84.25");
        assert_eq!(pages[1]["status"], Value::Null);
        assert_eq!(pages[1]["comment"], Value::Null);

        assert_eq!(pages[2]["period_id"], json!(period_2));
        assert_eq!(pages[2]["period_title"], "Resit");
        assert_eq!(pages[2]["student_id"], json!(s3.id));
        assert_eq!(pages[2]["score"], Value::Null);
        assert_eq!(pages[2]["status"], "exempt");
        assert_eq!(pages[2]["comment"], "Olympiad winner");

        // `updated_since` is inclusive on `published_at`.
        let ts_batch_2 = pages[1]["published_at"].as_str().unwrap();
        let since_resp = w
            .plugin_get(
                &reader,
                &format!(
                    "/courses/{}/final-grades?updated_since={}",
                    w.course,
                    urlencoding(ts_batch_2)
                ),
            )
            .await;
        assert_eq!(since_resp.status, 200);
        assert_eq!(since_resp.header("cache-control"), "no-store");
        let since_items = since_resp.json()["items"].as_array().unwrap().clone();
        assert_eq!(since_items.len(), 2);
        assert_eq!(since_items[0]["student_id"], json!(s3.id));
        assert_eq!(since_items[0]["period_id"], json!(period_1));
        assert_eq!(since_items[1]["student_id"], json!(s3.id));
        assert_eq!(since_items[1]["period_id"], json!(period_2));

        let future_resp = w
            .plugin_get(
                &reader,
                &format!(
                    "/courses/{}/final-grades?updated_since=2099-01-01T00:00:00Z",
                    w.course
                ),
            )
            .await;
        assert_eq!(future_resp.status, 200);
        let future_body = future_resp.json();
        assert_eq!(future_body["items"], json!([]));
        assert_eq!(future_body["next_cursor"], Value::Null);

        // Query validation checks.
        for bad in [
            format!("/courses/{}/final-grades?cursor=bad-cursor", w.course),
            format!("/courses/{}/final-grades?limit=0", w.course),
            format!("/courses/{}/final-grades?limit=101", w.course),
            format!(
                "/courses/{}/final-grades?updated_since=not-a-timestamp",
                w.course
            ),
        ] {
            w.plugin_get(&reader, &bad).await.problem(422);
        }
    })
    .await;
}

fn urlencoding(ts: &str) -> String {
    ts.replace('+', "%2B").replace(':', "%3A")
}
