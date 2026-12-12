//! The locked roles of ADR-0101 as sets of abilities. The course roles never change (they are
//! locked until the institution may make roles of its own), so `CourseRole::abilities` stays.
//! PR 1b stores the same sets in the catalog and checks them against these constants.

use crate::{Ability, AbilitySet, CourseRole};

/// A student of the course: learning, nothing else.
pub const COURSE_STUDENT: AbilitySet = AbilitySet::of(&[Ability::CourseLearn]);

/// An assistant: everything a teacher does except the root actions of ADR-0004.
pub const COURSE_ASSISTANT: AbilitySet = AbilitySet::of(&[
    Ability::CourseView,
    Ability::CourseEdit,
    Ability::RosterManage,
    Ability::ContentEdit,
    Ability::GradesManage,
    Ability::GradesView,
    Ability::ProgressManage,
]);

/// A teacher: an assistant, and publishing, group links, staff on the roster and final grades.
pub const COURSE_TEACHER: AbilitySet = COURSE_ASSISTANT.union(AbilitySet::of(&[
    Ability::CoursePublish,
    Ability::CourseLinkGroups,
    Ability::RosterManageStaff,
    Ability::FinalGradesManage,
]));

/// The owner of a course: a teacher who may also delete and hand over the course. Ownership is a
/// fact of the course, not a role.
pub const COURSE_OWNER: AbilitySet = COURSE_TEACHER.union(AbilitySet::of(&[Ability::CourseDelete]));

/// Everything but learning: an administrator is on no roster.
pub const FULL_ADMIN: AbilitySet = {
    let mut set = AbilitySet::EMPTY;
    let mut index = 0;
    while index < Ability::ALL.len() {
        let ability = Ability::ALL[index];
        if !matches!(ability, Ability::CourseLearn) {
            set = set.union(AbilitySet::of(&[ability]));
        }
        index += 1;
    }
    set
};

/// What any role on a unit gives, whatever its switches: to see the unit and its courses.
pub const UNIT_BASELINE: AbilitySet = AbilitySet::of(&[Ability::UnitsView, Ability::CourseView]);

/// What a student may hold: the abilities of an assistant or a student (ADR-0004: a student may
/// be an assistant). Everything else is for staff.
pub const STUDENT_ALLOWED: AbilitySet = COURSE_ASSISTANT.union(COURSE_STUDENT);

impl CourseRole {
    /// The abilities the role holds in its course.
    pub const fn abilities(self) -> AbilitySet {
        match self {
            Self::Teacher => COURSE_TEACHER,
            Self::Assistant => COURSE_ASSISTANT,
            Self::Student => COURSE_STUDENT,
        }
    }
}

#[cfg(test)]
mod tests;
