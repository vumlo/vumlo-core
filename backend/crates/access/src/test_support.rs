use common::Kind;
use uuid::Uuid;

use super::{Ability, AbilitySet, Actor, Audience, FULL_ADMIN};

/// What a test gives a user: the built-in institution roles of the catalog and the kind they
/// belong to, written out so that a test needs no database (ADR-0101). It is not what the API
/// shows (the API shows a kind and role ids) and it is not compiled into the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Staff holding `full_admin`.
    Admin,
    /// Staff holding `institution_teacher`.
    Teacher,
    /// A student holding no institution role.
    Student,
}

impl Role {
    /// The name a test prints for it (the golden file of `access` is written in these).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Teacher => "teacher",
            Self::Student => "student",
        }
    }

    pub fn kind(self) -> Kind {
        match self {
            Self::Admin | Self::Teacher => Kind::Staff,
            Self::Student => Kind::Student,
        }
    }

    pub fn abilities(self) -> AbilitySet {
        match self {
            Self::Admin => FULL_ADMIN,
            Self::Teacher => AbilitySet::of(&[Ability::CoursesCreate]),
            Self::Student => AbilitySet::EMPTY,
        }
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
        Self::new(user_id, role.kind(), role.abilities(), session_id, audience)
    }
}
