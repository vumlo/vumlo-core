//! The institution role the API shows for a person (ADR-0101, until PR 3). It is derived from what
//! the person is and holds, never stored: `admin` for whoever may define roles, else by kind.

use common::{Kind, Role};

use crate::{Ability, AbilitySet, STUDENT_ALLOWED};

/// The role a kind and institution abilities stand for: whoever may define roles is an admin, any
/// other staff a teacher.
pub fn role_of(kind: Kind, abilities: AbilitySet) -> Role {
    if abilities.has(Ability::RolesDefine) {
        return Role::Admin;
    }
    match kind {
        Kind::Staff => Role::Teacher,
        Kind::Student => Role::Student,
    }
}

/// May a person of this kind hold roles that give `abilities` (ADR-0101)? Staff may hold anything;
/// a student only what a student may, so that no role makes a student something else.
pub fn within_kind_cap(kind: Kind, abilities: AbilitySet) -> bool {
    kind == Kind::Staff || abilities.is_subset(STUDENT_ALLOWED)
}

#[cfg(test)]
mod tests;
