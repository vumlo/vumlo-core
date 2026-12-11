//! The vocabulary of org units (ADR-0094): the roles a person holds on a unit, the switches an
//! admin gives those roles, and the grant `teaching` hands to `authorize`. `org` stores the text.

use uuid::Uuid;

use common::{Kind, Role, text_enum};

use crate::{Ability, AbilitySet, UNIT_BASELINE, stored};

/// A person's role on a unit; it covers the unit and every unit below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitRole {
    Manager,
    Viewer,
}
text_enum!(UnitRole { Manager => "manager", Viewer => "viewer" });

/// A switch an admin gives a unit role. Viewing is implicit to any grant and has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitAbility {
    ViewGrades,
    EditContent,
    Grade,
    ManageRoster,
    ManageCourses,
    ManageUnits,
}
text_enum!(UnitAbility {
    ViewGrades => "view_grades",
    EditContent => "edit_content",
    Grade => "grade",
    ManageRoster => "manage_roster",
    ManageCourses => "manage_courses",
    ManageUnits => "manage_units",
});

impl UnitAbility {
    pub const ALL: [UnitAbility; 6] = [
        Self::ViewGrades,
        Self::EditContent,
        Self::Grade,
        Self::ManageRoster,
        Self::ManageCourses,
        Self::ManageUnits,
    ];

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

    /// What a unit role with these switches holds: the baseline every role on a unit gives, and
    /// the abilities of each switch.
    pub fn role_set(switches: impl IntoIterator<Item = UnitAbility>) -> AbilitySet {
        switches
            .into_iter()
            .fold(UNIT_BASELINE, |set, switch| set.union(switch.abilities()))
    }

    /// The switches a set of abilities holds, in the order of [`UnitAbility::ALL`]. A switch is
    /// held when the set holds all of its abilities; each has one that no other switch and no
    /// baseline gives, so the set of a role reads back as the switches it was made of.
    pub fn switches_of(set: AbilitySet) -> Vec<UnitAbility> {
        Self::ALL
            .into_iter()
            .filter(|switch| switch.abilities().is_subset(set))
            .collect()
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

/// The union of the abilities of every unit role that covers one unit: what [`authorize`] reads
/// for the actions of a unit and of the courses in it. Holding one at all is the implicit ability
/// to view.
///
/// [`authorize`]: crate::authorize
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitGrant {
    pub unit_id: Uuid,
    pub(crate) abilities: AbilitySet,
}

impl UnitGrant {
    /// A grant of the given switches. Any role on a unit gives its baseline.
    pub fn new(unit_id: Uuid, switches: impl IntoIterator<Item = UnitAbility>) -> Self {
        Self {
            unit_id,
            abilities: UnitAbility::role_set(switches),
        }
    }

    /// The grant made of ability names as the catalog stores them. A name that is no registered
    /// ability is ignored: it grants nothing here, and the grant adds nothing of its own.
    pub fn from_abilities(unit_id: Uuid, names: &[String]) -> Self {
        Self {
            unit_id,
            abilities: names
                .iter()
                .filter_map(|name| name.parse::<Ability>().ok())
                .fold(AbilitySet::EMPTY, |set, ability| {
                    set.union(AbilitySet::of(&[ability]))
                }),
        }
    }

    /// The grant made of switch names as `org` stores them today. A name that is no switch is an
    /// error, never a smaller grant: dropping it would silently take a right away (or, were the
    /// rule ever inverted, give one). Goes when the unit roles move to the catalog.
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

    /// The switches the grant holds, in the order of [`UnitAbility::ALL`].
    pub fn switches(self) -> Vec<UnitAbility> {
        UnitAbility::switches_of(self.abilities)
    }
}

/// May a user with this institution role hold a unit role? Staff; a student never.
pub fn unit_role_allowed(institution: Role) -> bool {
    stored::institution(institution).0 == Kind::Staff
}

#[cfg(test)]
mod tests;
