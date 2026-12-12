//! What a person may do, as data (ADR-0101): an ability, the set of them a role holds, and the
//! level a role is given at. The names are stored from PR 1b on, so they change only by migration.

use std::fmt;

use common::text_enum;

/// Where a role is given: the whole institution, one unit and the units under it, or one course.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Institution,
    Unit,
    Course,
}
text_enum!(Level { Institution => "institution", Unit => "unit", Course => "course" });

/// One thing a person may do. Each one belongs to one level; the first twelve are administration
/// and work only in a console session (ADR-0095).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ability {
    PeopleManage,
    SettingsView,
    AppDownloadsManage,
    ReportsView,
    TermsManage,
    GroupsView,
    GroupsManage,
    PluginsView,
    PluginsManage,
    MailView,
    MailManage,
    RolesDefine,
    CoursesViewAll,
    CoursesCreate,
    UnitsView,
    UnitsManage,
    UnitsManageCourses,
    CourseView,
    CourseEdit,
    CoursePublish,
    CourseDelete,
    CourseLinkGroups,
    RosterManage,
    RosterManageStaff,
    ContentEdit,
    GradesManage,
    GradesView,
    FinalGradesManage,
    ProgressManage,
    CourseLearn,
}
text_enum!(Ability {
    PeopleManage => "people.manage",
    SettingsView => "settings.view",
    AppDownloadsManage => "app_downloads.manage",
    ReportsView => "reports.view",
    TermsManage => "terms.manage",
    GroupsView => "groups.view",
    GroupsManage => "groups.manage",
    PluginsView => "plugins.view",
    PluginsManage => "plugins.manage",
    MailView => "mail.view",
    MailManage => "mail.manage",
    RolesDefine => "roles.define",
    CoursesViewAll => "courses.view_all",
    CoursesCreate => "courses.create",
    UnitsView => "units.view",
    UnitsManage => "units.manage",
    UnitsManageCourses => "units.manage_courses",
    CourseView => "course.view",
    CourseEdit => "course.edit",
    CoursePublish => "course.publish",
    CourseDelete => "course.delete",
    CourseLinkGroups => "course.link_groups",
    RosterManage => "roster.manage",
    RosterManageStaff => "roster.manage_staff",
    ContentEdit => "content.edit",
    GradesManage => "grades.manage",
    GradesView => "grades.view",
    FinalGradesManage => "final_grades.manage",
    ProgressManage => "progress.manage",
    CourseLearn => "course.learn",
});

impl Ability {
    /// Every ability, in the order of the bits of an [`AbilitySet`].
    pub const ALL: [Ability; 30] = [
        Self::PeopleManage,
        Self::SettingsView,
        Self::AppDownloadsManage,
        Self::ReportsView,
        Self::TermsManage,
        Self::GroupsView,
        Self::GroupsManage,
        Self::PluginsView,
        Self::PluginsManage,
        Self::MailView,
        Self::MailManage,
        Self::RolesDefine,
        Self::CoursesViewAll,
        Self::CoursesCreate,
        Self::UnitsView,
        Self::UnitsManage,
        Self::UnitsManageCourses,
        Self::CourseView,
        Self::CourseEdit,
        Self::CoursePublish,
        Self::CourseDelete,
        Self::CourseLinkGroups,
        Self::RosterManage,
        Self::RosterManageStaff,
        Self::ContentEdit,
        Self::GradesManage,
        Self::GradesView,
        Self::FinalGradesManage,
        Self::ProgressManage,
        Self::CourseLearn,
    ];

    /// The level the ability is held at.
    pub const fn level(self) -> Level {
        match self {
            Self::PeopleManage
            | Self::SettingsView
            | Self::AppDownloadsManage
            | Self::ReportsView
            | Self::TermsManage
            | Self::GroupsView
            | Self::GroupsManage
            | Self::PluginsView
            | Self::PluginsManage
            | Self::MailView
            | Self::MailManage
            | Self::RolesDefine
            | Self::CoursesViewAll
            | Self::CoursesCreate => Level::Institution,
            Self::UnitsView | Self::UnitsManage | Self::UnitsManageCourses => Level::Unit,
            Self::CourseView
            | Self::CourseEdit
            | Self::CoursePublish
            | Self::CourseDelete
            | Self::CourseLinkGroups
            | Self::RosterManage
            | Self::RosterManageStaff
            | Self::ContentEdit
            | Self::GradesManage
            | Self::GradesView
            | Self::FinalGradesManage
            | Self::ProgressManage
            | Self::CourseLearn => Level::Course,
        }
    }

    /// Administration: held in a console session only (ADR-0095).
    pub const fn console(self) -> bool {
        matches!(
            self,
            Self::PeopleManage
                | Self::SettingsView
                | Self::AppDownloadsManage
                | Self::ReportsView
                | Self::TermsManage
                | Self::GroupsView
                | Self::GroupsManage
                | Self::PluginsView
                | Self::PluginsManage
                | Self::MailView
                | Self::MailManage
                | Self::RolesDefine
        )
    }
}

impl Ability {
    /// The names of the console abilities, as the catalog stores them: what a query asks of
    /// `auth.accounts.abilities` to know whether a person may open the console.
    pub fn console_names() -> Vec<&'static str> {
        Self::ALL
            .into_iter()
            .filter(|ability| ability.console())
            .map(Self::as_str)
            .collect()
    }
}

/// A set of abilities: one bit for each of [`Ability::ALL`].
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct AbilitySet(u128);

impl AbilitySet {
    pub const EMPTY: Self = Self(0);

    pub const fn of(abilities: &[Ability]) -> Self {
        let mut bits = 0;
        let mut index = 0;
        while index < abilities.len() {
            bits |= 1 << abilities[index] as u32;
            index += 1;
        }
        Self(bits)
    }

    /// The set the named abilities make, as the catalog stores them. A name nobody registered
    /// holds nothing: it is ignored, not an error.
    pub fn from_names(names: &[String]) -> Self {
        names
            .iter()
            .filter_map(|name| name.parse::<Ability>().ok())
            .fold(Self::EMPTY, |set, ability| set.union(Self::of(&[ability])))
    }

    pub const fn has(self, ability: Ability) -> bool {
        self.0 & (1 << ability as u32) != 0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The abilities for which `keep` is true.
    pub fn filter(self, keep: impl Fn(Ability) -> bool) -> Self {
        self.iter()
            .filter(|ability| keep(*ability))
            .fold(Self::EMPTY, |set, ability| set.union(Self::of(&[ability])))
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Does `of` hold every ability this set holds?
    pub fn is_subset(self, of: Self) -> bool {
        self.0 & !of.0 == 0
    }

    /// The abilities held, in the order of [`Ability::ALL`].
    pub fn iter(self) -> impl Iterator<Item = Ability> {
        Ability::ALL
            .into_iter()
            .filter(move |ability| self.has(*ability))
    }
}

impl fmt::Debug for AbilitySet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set()
            .entries(self.iter().map(Ability::as_str))
            .finish()
    }
}

#[cfg(test)]
mod tests;
