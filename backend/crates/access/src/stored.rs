//! Today's stored institution roles, read as abilities. This is the one place that names them:
//! PR 1b-3 of ADR-0101 replaces it with the role catalog and deletes it.

use common::{Kind, Role};

use crate::{Ability, AbilitySet, FULL_ADMIN};

/// The kind and the institution abilities of a stored institution role.
pub fn institution(role: Role) -> (Kind, AbilitySet) {
    match role {
        Role::Admin => (Kind::Staff, FULL_ADMIN),
        Role::Teacher => (Kind::Staff, AbilitySet::of(&[Ability::CoursesCreate])),
        Role::Student => (Kind::Student, AbilitySet::EMPTY),
    }
}

/// The stored institution role a kind and abilities stand for: whoever may define roles is an
/// admin, any other staff a teacher.
pub fn role_of(kind: Kind, abilities: AbilitySet) -> Role {
    if abilities.has(Ability::RolesDefine) {
        return Role::Admin;
    }
    match kind {
        Kind::Staff => Role::Teacher,
        Kind::Student => Role::Student,
    }
}

#[cfg(test)]
mod tests;
