use super::*;
use crate::Level;

#[test]
fn full_admin_holds_everything_but_learning() {
    for ability in Ability::ALL {
        assert_eq!(
            FULL_ADMIN.has(ability),
            ability != Ability::CourseLearn,
            "{}",
            ability.as_str()
        );
    }
}

#[test]
fn only_the_course_student_role_learns() {
    assert!(COURSE_STUDENT.has(Ability::CourseLearn));
    assert!(STUDENT_ALLOWED.has(Ability::CourseLearn));
    for (name, set) in [
        ("teacher", COURSE_TEACHER),
        ("assistant", COURSE_ASSISTANT),
        ("owner", COURSE_OWNER),
        ("unit baseline", UNIT_BASELINE),
        ("full admin", FULL_ADMIN),
    ] {
        assert!(!set.has(Ability::CourseLearn), "{name}");
    }
}

#[test]
fn the_teacher_holds_what_the_assistant_holds_and_the_root_actions() {
    assert!(COURSE_ASSISTANT.is_subset(COURSE_TEACHER));
    let root = [
        Ability::CoursePublish,
        Ability::CourseLinkGroups,
        Ability::RosterManageStaff,
        Ability::FinalGradesManage,
    ];
    for ability in root {
        assert!(COURSE_TEACHER.has(ability), "{}", ability.as_str());
        assert!(!COURSE_ASSISTANT.has(ability), "{}", ability.as_str());
    }
    assert!(!COURSE_TEACHER.has(Ability::CourseDelete));
    assert!(COURSE_OWNER.has(Ability::CourseDelete));
    assert!(COURSE_TEACHER.is_subset(COURSE_OWNER));
}

#[test]
fn a_student_may_hold_an_assistant_or_student_role_and_no_teacher_role() {
    assert!(COURSE_ASSISTANT.is_subset(STUDENT_ALLOWED));
    assert!(COURSE_STUDENT.is_subset(STUDENT_ALLOWED));
    assert!(!COURSE_TEACHER.is_subset(STUDENT_ALLOWED));
    for ability in STUDENT_ALLOWED.iter() {
        assert_eq!(ability.level(), Level::Course, "{}", ability.as_str());
    }
}

#[test]
fn the_unit_baseline_views_the_unit_and_its_courses() {
    assert_eq!(
        UNIT_BASELINE,
        AbilitySet::of(&[Ability::UnitsView, Ability::CourseView])
    );
}

#[test]
fn each_course_role_holds_its_locked_set() {
    assert_eq!(CourseRole::Teacher.abilities(), COURSE_TEACHER);
    assert_eq!(CourseRole::Assistant.abilities(), COURSE_ASSISTANT);
    assert_eq!(CourseRole::Student.abilities(), COURSE_STUDENT);
}
