//! The vocabulary of org units (ADR-0094): the roles a person holds on a unit, the switches an
//! admin gives those roles, and the grant `teaching` hands to `authorize`. `org` stores the text.

use uuid::Uuid;

use common::{Kind, Role, text_enum};

use crate::{AbilitySet, stored};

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
}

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

/// May a user with this institution role hold a unit role? Staff; a student never.
pub fn unit_role_allowed(institution: Role) -> bool {
    stored::institution(institution).0 == Kind::Staff
}
