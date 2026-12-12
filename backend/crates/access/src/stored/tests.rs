use super::*;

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
