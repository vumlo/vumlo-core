//! Today's stored institution roles and unit switches, read as abilities. This is the one place
//! that names them: PR 1b replaces it with the role catalog and deletes it (ADR-0101).

use common::{Kind, Role};
use uuid::Uuid;

use crate::{Ability, AbilitySet, FULL_ADMIN, UNIT_BASELINE, UnitAbility, UnitGrant};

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

/// Everything a unit role can give: the baseline and every switch. An administrator in the
/// console holds this on every unit.
pub(crate) const UNIT_CARRIED: AbilitySet = {
    let mut set = UNIT_BASELINE;
    let mut index = 0;
    while index < UnitAbility::ALL.len() {
        set = set.union(UnitAbility::ALL[index].abilities());
        index += 1;
    }
    set
};

impl UnitGrant {
    /// A grant of the given switches. Any role on a unit gives its baseline.
    pub fn new(unit_id: Uuid, switches: impl IntoIterator<Item = UnitAbility>) -> Self {
        Self {
            unit_id,
            abilities: switches
                .into_iter()
                .fold(UNIT_BASELINE, |set, switch| set.union(switch.abilities())),
        }
    }

    /// The grant made of switch names as stored. A name that is no switch is an error, never a
    /// smaller grant: dropping it would silently take a right away (or, were the rule ever
    /// inverted, give one).
    pub fn from_names(unit_id: Uuid, names: &[String]) -> Result<Self, String> {
        let switches = names
            .iter()
            .map(|name| name.parse::<UnitAbility>())
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self::new(unit_id, switches))
    }

    /// Every switch: an admin's view of a unit.
    pub fn full(unit_id: Uuid) -> Self {
        Self::new(unit_id, UnitAbility::ALL)
    }

    /// The switches the grant holds, in the order of [`UnitAbility::ALL`]. A switch is held when
    /// the grant holds all of its abilities; each has one no other switch and no baseline gives.
    pub fn switches(self) -> Vec<UnitAbility> {
        UnitAbility::ALL
            .into_iter()
            .filter(|switch| switch.abilities().is_subset(self.abilities))
            .collect()
    }
}

#[cfg(test)]
mod tests;
