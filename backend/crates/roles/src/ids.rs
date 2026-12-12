//! The ids of the built-in roles. A migration seeds each row with its id (`0063`), so code names a
//! built-in role by a constant and never looks it up by key.

use access::{CourseRole, UnitRole};
use common::{Kind, Role};
use uuid::Uuid;

/// The institution's full administrator: every ability but learning.
pub const FULL_ADMIN: Uuid = Uuid::from_u128(0x019b0000_0000_7000_8000_000000000101);
/// The institution's teacher: may create courses.
pub const INSTITUTION_TEACHER: Uuid = Uuid::from_u128(0x019b0000_0000_7000_8000_000000000102);
pub const UNIT_MANAGER: Uuid = Uuid::from_u128(0x019b0000_0000_7000_8000_000000000201);
pub const UNIT_VIEWER: Uuid = Uuid::from_u128(0x019b0000_0000_7000_8000_000000000202);
pub const COURSE_TEACHER: Uuid = Uuid::from_u128(0x019b0000_0000_7000_8000_000000000301);
pub const COURSE_ASSISTANT: Uuid = Uuid::from_u128(0x019b0000_0000_7000_8000_000000000302);
pub const COURSE_STUDENT: Uuid = Uuid::from_u128(0x019b0000_0000_7000_8000_000000000303);

/// What a person is and which institution role they hold, for an institution role of the API
/// (ADR-0101, until PR 3 replaces the API's `role` with `kind` and `roles`): an admin is staff with
/// the full administrator, a teacher is staff with the teacher of the institution, a student is a
/// student with no role. The inverse of [`access::role_of`].
pub const fn of_role(role: Role) -> (Kind, Option<Uuid>) {
    match role {
        Role::Admin => (Kind::Staff, Some(FULL_ADMIN)),
        Role::Teacher => (Kind::Staff, Some(INSTITUTION_TEACHER)),
        Role::Student => (Kind::Student, None),
    }
}

/// The built-in role a unit role is.
pub const fn unit_role(role: UnitRole) -> Uuid {
    match role {
        UnitRole::Manager => UNIT_MANAGER,
        UnitRole::Viewer => UNIT_VIEWER,
    }
}

/// The unit role a built-in role is; `None` for any other id, a role of another level included.
pub fn unit_role_of(id: Uuid) -> Option<UnitRole> {
    [UnitRole::Manager, UnitRole::Viewer]
        .into_iter()
        .find(|role| unit_role(*role) == id)
}

/// The built-in role a course role is.
pub const fn course_role(role: CourseRole) -> Uuid {
    match role {
        CourseRole::Teacher => COURSE_TEACHER,
        CourseRole::Assistant => COURSE_ASSISTANT,
        CourseRole::Student => COURSE_STUDENT,
    }
}

/// The course role a built-in role is; `None` for any other id, a role of another level included.
pub fn course_role_of(id: Uuid) -> Option<CourseRole> {
    [
        CourseRole::Teacher,
        CourseRole::Assistant,
        CourseRole::Student,
    ]
    .into_iter()
    .find(|role| course_role(*role) == id)
}
