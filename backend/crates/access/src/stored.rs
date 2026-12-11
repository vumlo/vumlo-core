//! Today's stored institution roles and unit switches, read as abilities. This is the one place
//! that names them: PR 1b replaces it with the role catalog and deletes it (ADR-0101).

use common::{Kind, Role};

use crate::{Ability, AbilitySet, FULL_ADMIN, UnitAbility};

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

impl UnitAbility {
    /// What the switch gives a unit role.
    pub const fn abilities(self) -> AbilitySet {
        match self {
            Self::ViewGrades => AbilitySet::of(&[Ability::GradesView]),
            Self::EditContent => AbilitySet::of(&[Ability::ContentEdit, Ability::ProgressManage]),
            Self::Grade => AbilitySet::of(&[Ability::GradesManage, Ability::FinalGradesManage]),
            Self::ManageRoster => AbilitySet::of(&[
                Ability::RosterManage,
                Ability::RosterManageStaff,
                Ability::CourseLinkGroups,
            ]),
            Self::ManageCourses => AbilitySet::of(&[
                Ability::CoursePublish,
                Ability::CourseEdit,
                Ability::ProgressManage,
                Ability::UnitsManageCourses,
            ]),
            Self::ManageUnits => AbilitySet::of(&[Ability::UnitsManage]),
        }
    }
}

#[cfg(test)]
mod tests;
