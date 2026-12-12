use common::{Kind, Role};
use uuid::Uuid;

use super::{Ability, AbilitySet, Actor, Audience, FULL_ADMIN};

/// The kind and the institution abilities a test gives an actor of the role the API shows: the
/// built-in institution roles of the catalog, written out so that a test needs no database.
pub(crate) fn institution_of(role: Role) -> (Kind, AbilitySet) {
    match role {
        Role::Admin => (Kind::Staff, FULL_ADMIN),
        Role::Teacher => (Kind::Staff, AbilitySet::of(&[Ability::CoursesCreate])),
        Role::Student => (Kind::Student, AbilitySet::EMPTY),
    }
}

impl Actor {
    /// An actor for a test, built without a session, in the app. Not compiled into the server: only
    /// the extractors build an `Actor` there.
    pub fn for_tests(user_id: Uuid, role: Role, session_id: Uuid) -> Self {
        Self::for_tests_in(user_id, role, session_id, Audience::App)
    }

    /// Like [`Actor::for_tests`], in the given audience (ADR-0095).
    pub fn for_tests_in(user_id: Uuid, role: Role, session_id: Uuid, audience: Audience) -> Self {
        let (kind, abilities) = institution_of(role);
        Self::new(user_id, kind, abilities, session_id, audience)
    }
}
