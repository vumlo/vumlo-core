use super::*;
use crate::FULL_ADMIN;
use crate::test_support::institution_of;

#[test]
fn every_role_comes_back_from_its_kind_and_abilities() {
    for role in [Role::Admin, Role::Teacher, Role::Student] {
        let (kind, abilities) = institution_of(role);
        assert_eq!(role_of(kind, abilities), role);
    }
}

#[test]
fn whoever_may_define_roles_is_an_admin_whatever_else_they_hold() {
    assert_eq!(role_of(Kind::Staff, FULL_ADMIN), Role::Admin);
    assert_eq!(
        role_of(Kind::Staff, AbilitySet::of(&[Ability::RolesDefine])),
        Role::Admin
    );
}

#[test]
fn a_student_may_hold_only_what_a_student_may_and_staff_anything() {
    use crate::{COURSE_STUDENT, within_kind_cap};

    assert!(within_kind_cap(Kind::Student, AbilitySet::EMPTY));
    assert!(within_kind_cap(Kind::Student, COURSE_STUDENT));
    assert!(!within_kind_cap(Kind::Student, FULL_ADMIN));
    assert!(!within_kind_cap(
        Kind::Student,
        AbilitySet::of(&[Ability::CoursesCreate])
    ));
    assert!(within_kind_cap(Kind::Staff, FULL_ADMIN));
}

#[test]
fn staff_without_the_ability_to_define_roles_is_a_teacher_and_a_student_a_student() {
    assert_eq!(role_of(Kind::Staff, AbilitySet::EMPTY), Role::Teacher);
    assert_eq!(role_of(Kind::Student, AbilitySet::EMPTY), Role::Student);
}
