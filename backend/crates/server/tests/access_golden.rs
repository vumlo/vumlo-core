//! ADR-0101, PR 1a: every answer of `access`, recorded from the rules as they were before they
//! moved to abilities. The rules may be rewritten; this file may not change. A line is one
//! profile: who the actor is, what they hold on the course, and one character per question
//! (`O` allowed, `D` denied, `A` archived).
//!
//! `UPDATE_GOLDEN=1 cargo test -p server --test access_golden` rewrites the fixture. Do that
//! only on purpose, in a change that is meant to change the rules.

use std::fmt::Write as _;
use std::path::Path;

use ::access::test_support::Role;
use access::{
    AccessError, Action, Actor, Audience, ContractRole, CourseAccess, CourseRole, CourseStatus,
    PluginRoute, Release, UnitAbility, UnitGrant, Via, authorize, authorize_plugin_route,
    course_can, course_role_allowed, effective_unit_grant, group_role_allowed, implicit_access,
    implicit_course_owner, plugin_user, unit_role_allowed,
};
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

const UNIT: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001);
const USER: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0002);
const SESSION: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0003);

const ROLES: [Role; 3] = [Role::Admin, Role::Teacher, Role::Student];
const AUDIENCES: [Audience; 2] = [Audience::App, Audience::Console];
const MEMBERS: [Option<CourseRole>; 4] = [
    None,
    Some(CourseRole::Teacher),
    Some(CourseRole::Assistant),
    Some(CourseRole::Student),
];
const STATUSES: [CourseStatus; 3] = [
    CourseStatus::Draft,
    CourseStatus::Published,
    CourseStatus::Archived,
];
const COURSE_ROLES: [CourseRole; 3] = [
    CourseRole::Student,
    CourseRole::Teacher,
    CourseRole::Assistant,
];

/// What an actor holds on the unit a course sits in. Every unit rule is an OR of single switches,
/// so none, a role with no switch, each switch alone and all of them cover them.
#[derive(Clone, Copy)]
enum Unit {
    None,
    Empty,
    One(UnitAbility),
    All,
}

fn units() -> Vec<Unit> {
    let mut all = vec![Unit::None, Unit::Empty];
    all.extend(UnitAbility::ALL.map(Unit::One));
    all.push(Unit::All);
    all
}

impl Unit {
    fn held(self) -> Option<UnitGrant> {
        match self {
            Self::None => None,
            Self::Empty => Some(UnitGrant::new(UNIT, [])),
            Self::One(switch) => Some(UnitGrant::new(UNIT, [switch])),
            Self::All => Some(UnitGrant::full(UNIT)),
        }
    }

    fn label(self) -> String {
        match self {
            Self::None => "none".to_owned(),
            Self::Empty => "empty".to_owned(),
            Self::One(switch) => switch.as_str().to_owned(),
            Self::All => "all".to_owned(),
        }
    }
}

fn at() -> DateTime<Utc> {
    "2026-01-15T12:00:00Z".parse().expect("a fixed time")
}

fn actor(role: Role, audience: Audience) -> Actor {
    Actor::for_tests_in(USER, role, SESSION, audience)
}

fn code(actor: &Actor, action: Action) -> char {
    match authorize(actor, action) {
        Ok(()) => 'O',
        Err(AccessError::Denied) => 'D',
        Err(AccessError::Archived) => 'A',
        Err(AccessError::PasswordChangeRequired) => 'P',
    }
}

fn flag(value: bool) -> char {
    if value { '1' } else { '0' }
}

fn open() -> Release {
    Release {
        published: true,
        publish_at: None,
    }
}

fn closed() -> Release {
    Release {
        published: false,
        publish_at: None,
    }
}

fn timed(publish_at: DateTime<Utc>) -> Release {
    Release {
        published: true,
        publish_at: Some(publish_at),
    }
}

/// The course actions that take one `CourseAccess`, in the order of `Action`, with the name of
/// each column.
fn course_actions(access: CourseAccess) -> Vec<(&'static str, Action)> {
    vec![
        ("ArchiveCourse", Action::ArchiveCourse(access)),
        ("EditContent", Action::EditContent(access)),
        ("ChangeRoster", Action::ChangeRoster(access)),
        ("ChangeGroupLinks", Action::ChangeGroupLinks(access)),
        ("ViewCourse", Action::ViewCourse(access)),
        ("PublishCourse", Action::PublishCourse(access)),
        ("DeleteCourse", Action::DeleteCourse(access)),
        ("TransferOwnership", Action::TransferOwnership(access)),
        ("ManageContent", Action::ManageContent(access)),
        ("GradeAssignment", Action::GradeAssignment(access)),
        ("PublishGrades", Action::PublishGrades(access)),
        ("ViewGradebook", Action::ViewGradebook(access)),
        ("ManageGradebook", Action::ManageGradebook(access)),
        ("ViewOwnGrades", Action::ViewOwnGrades(access)),
        ("SubmitWork", Action::SubmitWork(access)),
        ("MarkDone", Action::MarkDone(access)),
        ("ViewOwnSubmission", Action::ViewOwnSubmission(access)),
        ("ViewSubmissions", Action::ViewSubmissions(access)),
        ("ManageRoster", Action::ManageRoster(access)),
        ("LinkGroups", Action::LinkGroups(access)),
        ("EditCourse", Action::EditCourse(access)),
        ("ViewOwnProgress", Action::ViewOwnProgress(access)),
        ("ViewProgress", Action::ViewProgress(access)),
        ("ManageProgress", Action::ManageProgress(access)),
        ("ViewFinalGrades", Action::ViewFinalGrades(access)),
        ("ManageFinalGrades", Action::ManageFinalGrades(access)),
        ("ViewOwnFinalGrades", Action::ViewOwnFinalGrades(access)),
    ]
}

/// `ManageMembership` for each target role, on the actor's own row and on another's.
fn membership_actions(access: CourseAccess) -> Vec<Action> {
    COURSE_ROLES
        .into_iter()
        .flat_map(|role| {
            [true, false].map(|target_is_actor| Action::ManageMembership {
                access,
                role,
                target_is_actor,
            })
        })
        .collect()
}

/// `ViewContent` with everything open, then with one thing closed at a time.
fn content_actions(access: CourseAccess) -> Vec<Action> {
    let at = at();
    let view = |module, submodule, item| Action::ViewContent {
        access,
        module,
        submodule,
        item,
        at,
    };
    vec![
        view(open(), Some(open()), Some(open())),
        view(closed(), Some(open()), Some(open())),
        view(open(), Some(closed()), Some(open())),
        view(open(), Some(open()), Some(timed(at + Duration::seconds(1)))),
        view(open(), Some(open()), Some(timed(at))),
    ]
}

fn via_text(via: Option<Via>) -> &'static str {
    via.map_or("-", Via::as_str)
}

fn render_course(out: &mut String) {
    let names: Vec<_> = course_actions(access_of(None, false, CourseStatus::Draft, Unit::None))
        .iter()
        .map(|(name, _)| *name)
        .collect();
    writeln!(out, "[course]").unwrap();
    writeln!(
        out,
        "# institution/audience/member/owner/status/unit  {} | ManageMembership: student, teacher, assistant, each self then other | ViewContent: all open, module closed, submodule closed, item later, item at | can: view_grades edit_content grade manage_roster manage_course manage_progress manage_final_grades | via",
        names.join(" ")
    )
    .unwrap();
    for role in ROLES {
        for audience in AUDIENCES {
            let actor = actor(role, audience);
            for member in MEMBERS {
                for owner in [false, true] {
                    for status in STATUSES {
                        for unit in units() {
                            let access = access_of(member, owner, status, unit);
                            let mut line = format!(
                                "{}/{}/{}/{}/{}/unit:{} ",
                                role.as_str(),
                                audience.as_str(),
                                member.map_or("none", CourseRole::as_str),
                                if owner { "owner" } else { "-" },
                                status.as_str(),
                                unit.label()
                            );
                            for (_, action) in course_actions(access) {
                                line.push(code(&actor, action));
                            }
                            line.push(' ');
                            for action in membership_actions(access) {
                                line.push(code(&actor, action));
                            }
                            line.push(' ');
                            for action in content_actions(access) {
                                line.push(code(&actor, action));
                            }
                            let can = course_can(&actor, access);
                            line.push_str(" can:");
                            for value in [
                                can.view_grades,
                                can.edit_content,
                                can.grade,
                                can.manage_roster,
                                can.manage_course,
                                can.manage_progress,
                                can.manage_final_grades,
                            ] {
                                line.push(flag(value));
                            }
                            write!(line, " via:{}", via_text(implicit_access(&actor, access)))
                                .unwrap();
                            writeln!(out, "{line}").unwrap();
                        }
                    }
                }
            }
        }
    }
}

fn access_of(
    member: Option<CourseRole>,
    owner: bool,
    status: CourseStatus,
    unit: Unit,
) -> CourseAccess {
    CourseAccess {
        role: member,
        is_owner: owner,
        status,
        unit_grant: unit.held(),
    }
}

fn render_unit(out: &mut String) {
    writeln!(out, "[unit]").unwrap();
    writeln!(
        out,
        "# institution/audience/unit  ViewUnit ManageUnitCourses ManageUnits on the effective grant, then on the held grant | list: the switches of the effective grant"
    )
    .unwrap();
    for role in ROLES {
        for audience in AUDIENCES {
            let actor = actor(role, audience);
            for unit in units() {
                let held = unit.held();
                let effective = effective_unit_grant(&actor, UNIT, held);
                let mut line = format!(
                    "{}/{}/unit:{} ",
                    role.as_str(),
                    audience.as_str(),
                    unit.label()
                );
                for grant in [effective, held] {
                    line.push(code(&actor, Action::ViewUnit(grant)));
                    line.push(code(&actor, Action::ManageUnitCourses(grant)));
                    line.push(code(&actor, Action::ManageUnits(grant)));
                    line.push(' ');
                }
                let list = match effective {
                    None => "-".to_owned(),
                    Some(grant) if grant.switches().is_empty() => "empty".to_owned(),
                    Some(grant) => grant
                        .switches()
                        .into_iter()
                        .map(UnitAbility::as_str)
                        .collect::<Vec<_>>()
                        .join(","),
                };
                write!(line, "list:{list}").unwrap();
                writeln!(out, "{line}").unwrap();
            }
        }
    }
}

fn render_institution(out: &mut String) {
    writeln!(out, "[institution]").unwrap();
    writeln!(
        out,
        "# institution/audience  ManageUsers ViewInstitutionSettings ManageAppDownloads ViewAdminReports ManageTerms ViewTerms ManageGroups ViewGroups ViewPlugins ManagePlugins ViewMail ManageMail ManageUnitRoleAbilities ViewAllCourses CreateCourse ViewOwnCourses ViewEditorProfiles ViewOwnUnits ManageOwnAccount | ViewFormerGrades, ViewFormerFinalGrades: no rows, rows | Module: [admin] [teacher] [student] [teacher, admin] | owner | plugin_user"
    )
    .unwrap();
    for role in ROLES {
        for audience in AUDIENCES {
            let actor = actor(role, audience);
            let mut line = format!("{}/{} ", role.as_str(), audience.as_str());
            for action in [
                Action::ManageUsers,
                Action::ViewInstitutionSettings,
                Action::ManageAppDownloads,
                Action::ViewAdminReports,
                Action::ManageTerms,
                Action::ViewTerms,
                Action::ManageGroups,
                Action::ViewGroups,
                Action::ViewPlugins,
                Action::ManagePlugins,
                Action::ViewMail,
                Action::ManageMail,
                Action::ManageUnitRoleAbilities,
                Action::ViewAllCourses,
                Action::CreateCourse,
                Action::ViewOwnCourses,
                Action::ViewEditorProfiles,
                Action::ViewOwnUnits,
                Action::ManageOwnAccount,
            ] {
                line.push(code(&actor, action));
            }
            line.push(' ');
            for has_rows in [false, true] {
                line.push(code(&actor, Action::ViewFormerGrades { has_rows }));
            }
            for has_rows in [false, true] {
                line.push(code(&actor, Action::ViewFormerFinalGrades { has_rows }));
            }
            line.push(' ');
            let module = |roles: &'static [ContractRole]| Action::Module {
                module: "golden",
                permission: "use",
                roles,
            };
            for roles in [
                &[ContractRole::Admin][..],
                &[ContractRole::Teacher][..],
                &[ContractRole::Student][..],
                &[ContractRole::Teacher, ContractRole::Admin][..],
            ] {
                line.push(code(&actor, module(roles)));
            }
            write!(
                line,
                " owner:{} plugin_user:{}",
                flag(implicit_course_owner(&actor)),
                plugin_user(&actor).role.as_str()
            )
            .unwrap();
            writeln!(out, "{line}").unwrap();
        }
    }
}

fn render_rules(out: &mut String) {
    writeln!(out, "[rules]").unwrap();
    for role in ROLES {
        let mut line = format!("{} course_role_allowed:", role.as_str());
        for course in COURSE_ROLES {
            write!(
                line,
                " {}={}",
                course.as_str(),
                flag(course_role_allowed(role.kind(), role.abilities(), course))
            )
            .unwrap();
        }
        write!(
            line,
            " group_role_allowed={} unit_role_allowed={}",
            flag(group_role_allowed(role.kind())),
            flag(unit_role_allowed(role.kind()))
        )
        .unwrap();
        writeln!(out, "{line}").unwrap();
    }
}

fn render_plugin_routes(out: &mut String) {
    const ROUTE_ROLES: [&[ContractRole]; 3] = [
        &[ContractRole::Admin],
        &[ContractRole::Teacher, ContractRole::Admin],
        &[ContractRole::Student],
    ];
    const ROUTE_COURSE_ROLES: [&[CourseRole]; 4] = [
        &[],
        &[CourseRole::Teacher],
        &[CourseRole::Student],
        &[CourseRole::Assistant, CourseRole::Teacher],
    ];
    writeln!(out, "[plugin_routes]").unwrap();
    writeln!(
        out,
        "# institution/member/owner  for each route roles ([admin], [teacher, admin], [student]) and course_roles ([], [teacher], [student], [assistant, teacher]): the call without a course, then with one"
    )
    .unwrap();
    for role in ROLES {
        let actor = actor(role, Audience::App);
        for member in MEMBERS {
            for owner in [false, true] {
                let course = access_of(member, owner, CourseStatus::Published, Unit::None);
                let mut line = format!(
                    "{}/{}/{} ",
                    role.as_str(),
                    member.map_or("none", CourseRole::as_str),
                    if owner { "owner" } else { "-" }
                );
                for roles in ROUTE_ROLES {
                    for course_roles in ROUTE_COURSE_ROLES {
                        let route = PluginRoute {
                            roles,
                            course_roles,
                        };
                        for course in [None, Some(course)] {
                            line.push(match authorize_plugin_route(&actor, route, course) {
                                Ok(()) => 'O',
                                Err(_) => 'D',
                            });
                        }
                        line.push(' ');
                    }
                }
                writeln!(out, "{}", line.trim_end()).unwrap();
            }
        }
    }
}

fn render() -> String {
    let mut out = String::new();
    render_course(&mut out);
    render_unit(&mut out);
    render_institution(&mut out);
    render_rules(&mut out);
    render_plugin_routes(&mut out);
    out
}

#[test]
fn the_rules_of_access_are_the_recorded_ones() {
    let rendered = render();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/access.txt");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().expect("a parent folder")).unwrap();
        std::fs::write(&path, &rendered).unwrap();
    }
    let recorded = std::fs::read_to_string(&path).expect("run once with UPDATE_GOLDEN=1");
    assert!(
        recorded == rendered,
        "the rules changed; diff {} against a fresh render",
        path.display()
    );
}
