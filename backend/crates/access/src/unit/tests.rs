use super::*;
use crate::{Ability, UNIT_BASELINE};

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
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

#[test]
fn a_grant_of_stored_abilities_holds_those_and_ignores_the_unregistered() {
    let unit = Uuid::now_v7();
    let grant = UnitGrant::from_abilities(
        unit,
        &names(&["units.view", "course.view", "grades.view", "mod.thing"]),
    );
    assert_eq!(grant.unit_id, unit);
    assert_eq!(
        grant.abilities,
        AbilitySet::of(&[Ability::UnitsView, Ability::CourseView, Ability::GradesView])
    );
    assert_eq!(
        UnitGrant::from_abilities(unit, &names(&["mod.thing"])).abilities,
        AbilitySet::EMPTY
    );
}

/// What a unit role can give is capped here, in the resolver, not by whoever writes the catalog:
/// a row naming `course.delete` (the root action of the owner) or an institution ability on a unit
/// role grants nothing.
#[test]
fn a_grant_never_holds_what_no_unit_role_can_give() {
    let unit = Uuid::now_v7();
    let grant = UnitGrant::from_abilities(
        unit,
        &names(&[
            "units.view",
            "course.view",
            "course.delete",
            "people.manage",
            "roles.define",
        ]),
    );
    assert_eq!(grant.abilities, UNIT_BASELINE);
}

#[test]
fn a_role_set_is_the_baseline_and_the_abilities_of_its_switches() {
    assert_eq!(UnitAbility::role_set([]), UNIT_BASELINE);
    assert_eq!(
        UnitAbility::role_set([UnitAbility::ViewGrades]),
        UNIT_BASELINE.union(AbilitySet::of(&[Ability::GradesView]))
    );
    // `progress.manage` comes from both switches and is held once.
    let both = UnitAbility::role_set([UnitAbility::EditContent, UnitAbility::ManageCourses]);
    assert_eq!(
        both,
        UNIT_BASELINE
            .union(UnitAbility::EditContent.abilities())
            .union(UnitAbility::ManageCourses.abilities())
    );
    assert_eq!(
        both.iter()
            .filter(|a| *a == Ability::ProgressManage)
            .count(),
        1
    );
}

#[test]
fn switches_of_a_set_that_only_one_switch_made_is_that_switch() {
    assert_eq!(
        UnitAbility::switches_of(UnitAbility::role_set([UnitAbility::EditContent])),
        [UnitAbility::EditContent]
    );
    assert_eq!(UnitAbility::switches_of(UNIT_BASELINE), []);
    assert_eq!(
        UnitAbility::switches_of(UnitAbility::role_set(UnitAbility::ALL)),
        UnitAbility::ALL
    );
}
