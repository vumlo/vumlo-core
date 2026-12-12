use super::*;
use crate::UNIT_BASELINE;

#[test]
fn every_role_comes_back_from_its_kind_and_abilities() {
    for role in [Role::Admin, Role::Teacher, Role::Student] {
        let (kind, abilities) = institution(role);
        assert_eq!(role_of(kind, abilities), role);
    }
}

#[test]
fn each_institution_role_has_its_kind_and_abilities() {
    assert_eq!(institution(Role::Admin), (Kind::Staff, FULL_ADMIN));
    assert_eq!(
        institution(Role::Teacher),
        (Kind::Staff, AbilitySet::of(&[Ability::CoursesCreate]))
    );
    assert_eq!(
        institution(Role::Student),
        (Kind::Student, AbilitySet::EMPTY)
    );
}

#[test]
fn each_switch_maps_to_the_abilities_the_spec_lists() {
    use Ability::*;
    let expected = [
        (UnitAbility::ViewGrades, AbilitySet::of(&[GradesView])),
        (
            UnitAbility::EditContent,
            AbilitySet::of(&[ContentEdit, ProgressManage]),
        ),
        (
            UnitAbility::Grade,
            AbilitySet::of(&[GradesManage, FinalGradesManage]),
        ),
        (
            UnitAbility::ManageRoster,
            AbilitySet::of(&[RosterManage, RosterManageStaff, CourseLinkGroups]),
        ),
        (
            UnitAbility::ManageCourses,
            AbilitySet::of(&[
                CoursePublish,
                CourseEdit,
                ProgressManage,
                UnitsManageCourses,
            ]),
        ),
        (UnitAbility::ManageUnits, AbilitySet::of(&[UnitsManage])),
    ];
    for (switch, abilities) in expected {
        assert_eq!(switch.abilities(), abilities, "{}", switch.as_str());
    }
}

#[test]
fn every_switch_has_an_ability_no_other_switch_and_the_baseline_have() {
    for switch in UnitAbility::ALL {
        let others = UnitAbility::ALL
            .into_iter()
            .filter(|other| *other != switch)
            .fold(UNIT_BASELINE, |set, other| set.union(other.abilities()));
        assert!(
            !switch.abilities().is_subset(others),
            "{} could not be read back from a set of abilities",
            switch.as_str()
        );
    }
}
