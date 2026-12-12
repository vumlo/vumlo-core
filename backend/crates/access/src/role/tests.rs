use super::*;
use crate::FULL_ADMIN;
use crate::test_support::Role;

#[test]
fn the_console_opens_for_any_console_ability_and_never_for_a_student() {
    assert!(opens_console(Kind::Staff, FULL_ADMIN));
    assert!(opens_console(
        Kind::Staff,
        AbilitySet::of(&[Ability::MailView])
    ));
    assert!(!opens_console(
        Kind::Staff,
        AbilitySet::of(&[Ability::CoursesCreate])
    ));
    assert!(!opens_console(Kind::Student, FULL_ADMIN));
    assert!(!opens_console(Kind::Staff, AbilitySet::EMPTY));
}

#[test]
fn the_console_abilities_are_named_for_the_database() {
    let names = Ability::console_names();
    assert!(names.contains(&"people.manage"));
    assert!(names.contains(&"roles.define"));
    assert!(!names.contains(&"courses.create"));
    assert_eq!(
        names.len(),
        Ability::ALL
            .iter()
            .filter(|ability| ability.console())
            .count()
    );
}

#[test]
fn a_contract_role_is_what_role_of_was() {
    for (role, contract) in [
        (Role::Admin, ContractRole::Admin),
        (Role::Teacher, ContractRole::Teacher),
        (Role::Student, ContractRole::Student),
    ] {
        assert_eq!(contract_role(role.kind(), role.abilities()), contract);
    }
}

#[test]
fn a_contract_role_text_round_trips() {
    for role in [
        ContractRole::Admin,
        ContractRole::Teacher,
        ContractRole::Student,
    ] {
        assert_eq!(role.as_str().parse::<ContractRole>(), Ok(role));
    }
    assert!("owner".parse::<ContractRole>().is_err());
}

#[test]
fn whoever_may_define_roles_is_an_admin_whatever_else_they_hold() {
    assert_eq!(contract_role(Kind::Staff, FULL_ADMIN), ContractRole::Admin);
    assert_eq!(
        contract_role(Kind::Staff, AbilitySet::of(&[Ability::RolesDefine])),
        ContractRole::Admin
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
    assert_eq!(
        contract_role(Kind::Staff, AbilitySet::EMPTY),
        ContractRole::Teacher
    );
    assert_eq!(
        contract_role(Kind::Student, AbilitySet::EMPTY),
        ContractRole::Student
    );
}
