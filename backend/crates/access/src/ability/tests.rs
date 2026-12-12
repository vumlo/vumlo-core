use super::*;

/// The names ADR-0101 fixes, in order. PR 1b stores them, so a change here is a migration.
const NAMES: [&str; 30] = [
    "people.manage",
    "settings.view",
    "app_downloads.manage",
    "reports.view",
    "terms.manage",
    "groups.view",
    "groups.manage",
    "plugins.view",
    "plugins.manage",
    "mail.view",
    "mail.manage",
    "roles.define",
    "courses.view_all",
    "courses.create",
    "units.view",
    "units.manage",
    "units.manage_courses",
    "course.view",
    "course.edit",
    "course.publish",
    "course.delete",
    "course.link_groups",
    "roster.manage",
    "roster.manage_staff",
    "content.edit",
    "grades.manage",
    "grades.view",
    "final_grades.manage",
    "progress.manage",
    "course.learn",
];

#[test]
fn the_names_are_the_ones_the_spec_fixes() {
    assert_eq!(Ability::ALL.map(Ability::as_str), NAMES);
}

#[test]
fn every_name_parses_back_to_its_ability() {
    for ability in Ability::ALL {
        assert_eq!(ability.as_str().parse::<Ability>(), Ok(ability));
    }
    assert!("course.teach".parse::<Ability>().is_err());
}

#[test]
fn a_set_holds_what_it_was_made_of_and_nothing_else() {
    let set = AbilitySet::of(&[Ability::GradesView, Ability::CourseLearn]);
    assert!(set.has(Ability::GradesView));
    assert!(set.has(Ability::CourseLearn));
    assert!(!set.has(Ability::GradesManage));
    assert_eq!(
        set.iter().collect::<Vec<_>>(),
        [Ability::GradesView, Ability::CourseLearn]
    );
    assert!(AbilitySet::EMPTY.is_empty());
    assert!(!set.is_empty());

    let wider = set.union(AbilitySet::of(&[Ability::PeopleManage]));
    assert!(set.is_subset(wider));
    assert!(!wider.is_subset(set));
    assert!(set.is_subset(set));

    assert_eq!(
        wider.filter(|ability| ability != Ability::GradesView),
        AbilitySet::of(&[Ability::PeopleManage, Ability::CourseLearn])
    );
}

#[test]
fn every_ability_has_its_own_bit() {
    let all = Ability::ALL.iter().fold(AbilitySet::EMPTY, |set, ability| {
        set.union(AbilitySet::of(&[*ability]))
    });
    assert_eq!(all.iter().count(), Ability::ALL.len());
}

#[test]
fn console_abilities_are_institution_abilities() {
    for ability in Ability::ALL {
        if ability.console() {
            assert_eq!(ability.level(), Level::Institution, "{}", ability.as_str());
        }
    }
    assert!(Ability::RolesDefine.console());
    assert!(!Ability::CoursesCreate.console());
    assert!(!Ability::CoursesViewAll.console());
}

#[test]
fn each_ability_has_its_level() {
    assert_eq!(Ability::CoursesCreate.level(), Level::Institution);
    assert_eq!(Ability::UnitsView.level(), Level::Unit);
    assert_eq!(Ability::UnitsManageCourses.level(), Level::Unit);
    assert_eq!(Ability::CourseView.level(), Level::Course);
    assert_eq!(Ability::CourseLearn.level(), Level::Course);
}

#[test]
fn a_set_made_of_names_ignores_the_ones_nobody_registered() {
    let names = ["courses.create".to_owned(), "no.such".to_owned()];
    assert_eq!(
        AbilitySet::from_names(&names),
        AbilitySet::of(&[Ability::CoursesCreate])
    );
    assert_eq!(AbilitySet::from_names(&[]), AbilitySet::EMPTY);
}
