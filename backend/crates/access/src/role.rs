//! What a kind and institution abilities stand for. The role names that remain are the contract
//! ones (ADR-0101): a plugin and a module still say `admin`, `teacher` or `student`, until PR 4
//! replaces both with abilities. Nothing else names a role.

use common::{Kind, text_enum};

use crate::{Ability, AbilitySet, STUDENT_ALLOWED};

/// The role names of the plugin contract `api = "2"` and of module permissions. A person is one of
/// them by what they are and hold ([`contract_role`]); it is derived, never stored, and nothing
/// else decides by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractRole {
    Admin,
    Teacher,
    Student,
}
text_enum!(ContractRole { Admin => "admin", Teacher => "teacher", Student => "student" });

/// The contract role a kind and institution abilities stand for: whoever may define roles is an
/// admin, any other staff a teacher.
pub fn contract_role(kind: Kind, abilities: AbilitySet) -> ContractRole {
    if abilities.has(Ability::RolesDefine) {
        return ContractRole::Admin;
    }
    match kind {
        Kind::Staff => ContractRole::Teacher,
        Kind::Student => ContractRole::Student,
    }
}

/// May a person of this kind hold roles that give `abilities` (ADR-0101)? Staff may hold anything;
/// a student only what a student may, so that no role makes a student something else.
pub fn within_kind_cap(kind: Kind, abilities: AbilitySet) -> bool {
    kind == Kind::Staff || abilities.is_subset(STUDENT_ALLOWED)
}

/// May a person of this kind and abilities open the admin console (ADR-0095)? Staff holding at
/// least one console ability; a student never, whatever a stored role says.
pub fn opens_console(kind: Kind, abilities: AbilitySet) -> bool {
    kind == Kind::Staff && abilities.iter().any(Ability::console)
}

#[cfg(test)]
mod tests;
