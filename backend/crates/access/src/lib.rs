//! The only place that decides who may do what (ADR-0004, ADR-0019). Deny by default.

use chrono::{DateTime, Utc};
use uuid::Uuid;

mod ability;
mod actor;
mod builtin;
mod extract;
mod plugin;
mod role;
#[cfg(any(test, feature = "testing"))]
pub mod test_support;
mod unit;

pub use ability::{Ability, AbilitySet, Level};
pub use actor::{Actor, Audience, PendingActor};
pub use builtin::{
    COURSE_ASSISTANT, COURSE_OWNER, COURSE_STUDENT, COURSE_TEACHER, FULL_ADMIN, STUDENT_ALLOWED,
    UNIT_BASELINE,
};
pub use extract::{ActorSource, Authenticated};
pub use plugin::{
    AuthenticatedPlugin, CourseScope, PluginCaller, PluginRoute, PluginSource, PluginUser, Scope,
    authorize_plugin, authorize_plugin_course, authorize_plugin_route, plugin_course_filter,
    plugin_user,
};
pub use role::{ContractRole, contract_role, opens_console, within_kind_cap};
pub use unit::{UnitAbility, UnitGrant, UnitRole, unit_role_allowed};

use common::{ApiError, Kind, text_enum};

/// The user's role in the course. The owner is a `Teacher`
/// whose course has `owner_id` set to them; that fact travels in [`CourseAccess::is_owner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CourseRole {
    Teacher,
    Assistant,
    Student,
}
text_enum!(CourseRole { Teacher => "teacher", Assistant => "assistant", Student => "student" });

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CourseStatus {
    Draft,
    Published,
    Archived,
}
text_enum!(CourseStatus { Draft => "draft", Published => "published", Archived => "archived" });

/// How one actor relates to one course. `teaching` fills it from the database; the rules that
/// read it live only here. An admin has no membership: `role` is `None` for them. `unit_grant` is
/// what the actor's unit roles give them on the unit the course sits in (ADR-0094).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CourseAccess {
    pub role: Option<CourseRole>,
    pub is_owner: bool,
    pub status: CourseStatus,
    pub unit_grant: Option<UnitGrant>,
}

impl CourseAccess {
    /// A student of the course: on the roster as a student, whatever their institution role.
    pub fn is_student(self) -> bool {
        self.role == Some(CourseRole::Student)
    }
}

/// What decides whether one module or item is open to students: its status and `publish_at`
/// (ADR-0010). `content` fills it from its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Release {
    pub published: bool,
    pub publish_at: Option<DateTime<Utc>>,
}

impl Release {
    /// Published, and `publish_at` is not after `at` (a `publish_at` equal to `at` counts).
    fn is_open_at(self, at: DateTime<Utc>) -> bool {
        self.published && self.publish_at.is_none_or(|publish_at| publish_at <= at)
    }
}

/// What an actor wants to do. The resource a variant needs travels inside it, so course-level
/// actions can be added as new variants without touching existing callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Read or change one's own profile, password and sessions; log out.
    ManageOwnAccount,
    /// A permission an optional module declared in its manifest (ADR-0066): `roles` are the
    /// contract roles that hold it (PR 4 of ADR-0101 replaces them with abilities). The module and
    /// the permission name are for the record.
    Module {
        module: &'static str,
        permission: &'static str,
        roles: &'static [ContractRole],
    },
    /// Archive a course and restore it (ADR-0048). A root action: the owner, a course teacher and
    /// admins (ADR-0004). Ignores the status: it is how a course leaves `archived`.
    ArchiveCourse(CourseAccess),
    /// Write content: create, change, publish, reorder and delete modules and items (ADR-0004).
    /// Staff and admins. [`Action::ManageContent`] is its reading half.
    EditContent(CourseAccess),
    /// Restore an exclusion (ADR-0033). The rule of [`Action::ManageRoster`], which is the reading
    /// half.
    ChangeRoster(CourseAccess),
    /// Link and unlink a group (ADR-0040). The rule of [`Action::LinkGroups`], which is the reading
    /// half.
    ChangeGroupLinks(CourseAccess),
    /// Create, list, change, disable and reset users, institution-wide.
    ManageUsers,
    /// Read the institution settings an admin sees, including the mode and the allowed domains
    /// (ADR-0044). The public profile needs no action: it needs no session.
    ViewInstitutionSettings,
    /// Set the links to the desktop app's installers (ADR-0064). Admins only.
    ManageAppDownloads,
    /// Read the administrator reports: people summary and facts, courses of the institution, term
    /// statistics and the audit log (ADR-0053).
    ViewAdminReports,
    /// List every regular course of the institution, with its owner, term and size. Course
    /// oversight, not administration: an administrator reads and edits any course without being
    /// enrolled, and this is how they find one (the console split keeps it with the courses).
    ViewAllCourses,
    /// Create a course; the creator becomes its owner.
    CreateCourse,
    /// List the courses one belongs to. Which ones is decided per course by `ViewCourse`.
    ViewOwnCourses,
    /// Read a course and its roster. A student sees it once it is published, and still when it is
    /// archived (ADR-0048).
    ViewCourse(CourseAccess),
    /// Move a course from draft to published (ADR-0019).
    PublishCourse(CourseAccess),
    /// Add, change or remove a member who holds (or will hold) `role`. Students can be enrolled in
    /// a draft; an archived course takes no change (ADR-0048). `target_is_actor` is set when the
    /// member is the actor themselves: a unit grant alone never puts its holder on, or takes them
    /// off, the roster (ADR-0094), or a manager could make themselves staff past the admin's switches.
    ManageMembership {
        access: CourseAccess,
        role: CourseRole,
        target_is_actor: bool,
    },
    DeleteCourse(CourseAccess),
    TransferOwnership(CourseAccess),
    /// View the drafts of a course's content (ADR-0004). Reading only, in every status; writing is
    /// [`Action::EditContent`].
    ManageContent(CourseAccess),
    /// Read one module, sub-module or item (ADR-0010, ADR-0020). Staff and admins see drafts; a
    /// student sees it only if the course and every row on the path to it are open at `at`.
    ///
    /// `module` is the top-level module on the path, `submodule` is set when the target is a
    /// sub-module or lies in one, and `item` is set when the target is an item. `policy` has no
    /// clock: the caller reads the time once and passes it in.
    ViewContent {
        access: CourseAccess,
        module: Release,
        submodule: Option<Release>,
        item: Option<Release>,
        at: DateTime<Utc>,
    },
    /// Read the profiles the document editor enforces (ADR-0025), to build its toolbar.
    ViewEditorProfiles,
    /// Save a draft grade (ADR-0028). Staff and admins; not in an archived course.
    GradeAssignment(CourseAccess),
    /// Copy draft grades to published (ADR-0028). Staff and admins; not in an archived course.
    PublishGrades(CourseAccess),
    /// Read the staff gradebook of a course, with every draft value (ADR-0028).
    ViewGradebook(CourseAccess),
    /// Change how a course turns points into a result: the target, the pass mark, the layout and
    /// the groups (ADR-0089). Staff and admins; not in an archived course.
    ManageGradebook(CourseAccess),
    /// Read one's own published grades: only a student of a published or archived course
    /// (ADR-0028, ADR-0048). Staff and admins use the gradebook instead.
    ViewOwnGrades(CourseAccess),
    /// Read one's own published grades in a course one is no longer on the roster of (ADR-0037).
    /// The caller found published grades of the actor in that course; without any there is
    /// nothing to read.
    ViewFormerGrades {
        has_rows: bool,
    },
    /// Save, discard and submit one's own work (ADR-0035): only a student of a published course
    /// (of an archived one the answer is `Archived`). Whether the course lets the student see the
    /// assignment is `ViewContent`'s business.
    SubmitWork(CourseAccess),
    /// Mark an item of the course done, or take the mark off (ADR-0092): only a student of a
    /// published course (of an archived one the answer is `Archived`). Whether the student may see
    /// the item, and whether a rule has opened it, are not decided here.
    MarkDone(CourseAccess),
    /// Read one's own draft and attempts (ADR-0035): only a student of a published or archived course.
    ViewOwnSubmission(CourseAccess),
    /// Read the submitted attempts of a course's students (ADR-0035). Staff and admins, any
    /// course status. Drafts are never read through this: the queries do not select them.
    ViewSubmissions(CourseAccess),
    /// List the group links and the exclusions (ADR-0033). The rights of the matrix row "Enroll/remove
    /// students". Reading only, in every status; writing is [`Action::ChangeRoster`].
    ManageRoster(CourseAccess),
    /// Read the groups a course can be linked to (ADR-0040). The owner, a course teacher and
    /// admins, not an assistant: a linked group puts its students on the roster, and the roster
    /// shows their names. Reading only; writing is [`Action::ChangeGroupLinks`].
    LinkGroups(CourseAccess),
    /// Change a course's title, term, code and description (ADR-0033, ADR-0048). Not a root action;
    /// not in an archived course.
    EditCourse(CourseAccess),
    /// Create, change and delete terms (ADR-0032).
    ManageTerms,
    /// Read terms: the list a course's term is picked from (ADR-0032).
    ViewTerms,
    /// Create, change and delete groups, subgroups and their members (ADR-0032).
    ManageGroups,
    /// Read groups, subgroups and their members. Admins only until task 015 decides how teachers
    /// pick a group (ADR-0032).
    ViewGroups,
    /// List the units one holds a role in. Which ones is decided by the grants themselves.
    ViewOwnUnits,
    /// Read a unit, its roles and its courses (ADR-0094): an admin, or any grant on it. `None` is
    /// "no grant on that unit".
    ViewUnit(Option<UnitGrant>),
    /// Create a course in a unit, or put a course into one or take it out: an admin, or
    /// `manage_courses` on the unit. Carries no [`CourseAccess`], so an archived course may move.
    ManageUnitCourses(Option<UnitGrant>),
    /// Create, rename, move and delete a unit, and grant or revoke roles on it: an admin, or
    /// `manage_units` on its parent (the caller passes the grant on the parent; a top-level unit
    /// has none).
    ManageUnits(Option<UnitGrant>),
    /// Change what the unit roles may do. Admins only.
    ManageUnitRoleAbilities,
    /// Read the installed plugins, their settings and the log of their calls (ADR-0095). Console
    /// administrators only.
    ViewPlugins,
    /// Switch a plugin on or off, change what it may reach and its settings (ADR-0095). Console
    /// administrators only.
    ManagePlugins,
    /// Read one's own course progress (ADR-0099): only a student of a published or archived
    /// course. Staff, admins, unit viewers and draft courses receive `Denied`.
    ViewOwnProgress(CourseAccess),
    /// Read the course progress matrix of active students (ADR-0099). Staff, admins, and unit
    /// grants with `ViewGrades`, in any course status.
    ViewProgress(CourseAccess),
    /// Change course completion settings (ADR-0099). Admin, course staff (including assistant),
    /// and unit grants with `EditContent` or `ManageCourses`; not in an archived course.
    ManageProgress(CourseAccess),
    /// Read course final-grade periods, board, suggestions, and history (ADR-0100).
    /// Staff (including assistant), admins, and unit grants with `ViewGrades`, in any status.
    ViewFinalGrades(CourseAccess),
    /// Create/update/delete final-grade periods, save drafts, apply suggestions, and publish final
    /// grades (ADR-0100). Admin, owner, teacher, and unit grants with `Grade` (excludes
    /// `CourseRole::Assistant`); not in an archived course.
    ManageFinalGrades(CourseAccess),
    /// Read one's own published final grades in a published or archived course (ADR-0100).
    ViewOwnFinalGrades(CourseAccess),
    /// Read one's own published final grades in a course one is no longer on the roster of
    /// (ADR-0037, ADR-0100).
    ViewFormerFinalGrades {
        has_rows: bool,
    },
    /// Read the mail queue and the delivery journal (ADR-0095). Console administrators only.
    ViewMail,
    /// Put dead mail back in the queue (ADR-0095). Console administrators only.
    ManageMail,
}

impl Action {
    /// The course an action writes to, for the actions that a closed (archived) course refuses
    /// (ADR-0048). `None` for reading, and for the root actions that still work on an archived
    /// course: restoring, deleting and handing it over.
    fn written_course(self) -> Option<CourseAccess> {
        match self {
            Self::ManageMembership { access, .. }
            | Self::EditCourse(access)
            | Self::EditContent(access)
            | Self::ChangeRoster(access)
            | Self::ChangeGroupLinks(access)
            | Self::GradeAssignment(access)
            | Self::PublishGrades(access)
            | Self::ManageGradebook(access)
            | Self::SubmitWork(access)
            | Self::MarkDone(access)
            | Self::ManageProgress(access)
            | Self::ManageFinalGrades(access) => Some(access),
            Self::ManageOwnAccount
            | Self::Module { .. }
            | Self::ManageUsers
            | Self::ViewInstitutionSettings
            | Self::ManageAppDownloads
            | Self::ViewAdminReports
            | Self::ViewPlugins
            | Self::ManagePlugins
            | Self::ViewMail
            | Self::ManageMail
            | Self::ViewAllCourses
            | Self::CreateCourse
            | Self::ViewOwnCourses
            | Self::ViewCourse(_)
            | Self::PublishCourse(_)
            | Self::ArchiveCourse(_)
            | Self::DeleteCourse(_)
            | Self::TransferOwnership(_)
            | Self::ManageContent(_)
            | Self::ViewContent { .. }
            | Self::ViewEditorProfiles
            | Self::ViewGradebook(_)
            | Self::ViewOwnGrades(_)
            | Self::ViewFormerGrades { .. }
            | Self::ViewOwnSubmission(_)
            | Self::ViewSubmissions(_)
            | Self::ViewOwnProgress(_)
            | Self::ViewProgress(_)
            | Self::ViewFinalGrades(_)
            | Self::ViewOwnFinalGrades(_)
            | Self::ViewFormerFinalGrades { .. }
            | Self::ManageRoster(_)
            | Self::LinkGroups(_)
            | Self::ManageTerms
            | Self::ViewTerms
            | Self::ManageGroups
            | Self::ViewGroups
            | Self::ViewOwnUnits
            | Self::ViewUnit(_)
            | Self::ManageUnitCourses(_)
            | Self::ManageUnits(_)
            | Self::ManageUnitRoleAbilities => None,
        }
    }
}

impl CourseStatus {
    /// Students see a course in these statuses: while it runs and after it ended (ADR-0048).
    fn is_open_to_students(self) -> bool {
        matches!(self, Self::Published | Self::Archived)
    }
}

/// May a person of this kind holding these institution abilities have the `course` role
/// (ADR-0004)? Whoever may define roles holds no course role: they act as implicit owners. A
/// student only a course role a student may hold.
pub fn course_role_allowed(kind: Kind, abilities: AbilitySet, course: CourseRole) -> bool {
    !abilities.has(Ability::RolesDefine)
        && (kind != Kind::Student || course.abilities().is_subset(STUDENT_ALLOWED))
}

/// May a person of this kind be a member of a group? Only students (ADR-0032).
pub fn group_role_allowed(kind: Kind) -> bool {
    kind == Kind::Student
}

/// True when the actor acts in any course as its implicit owner, without a membership. Such
/// actions are audited.
pub fn implicit_course_owner(actor: &Actor) -> bool {
    actor.abilities().has(Ability::RolesDefine)
}

/// The abilities the actor holds at the institution in this session. A student holds none a
/// student may not hold (ADR-0004, ADR-0037). Administration works only in a console session, and
/// so do the abilities of units (ADR-0095); an administrator's app session still runs any course.
/// `GET /me` tells the person these as `can`, so that a screen decides by what counts, never by a
/// role name.
pub fn institution_can(actor: &Actor) -> AbilitySet {
    let held = match actor.kind() {
        Kind::Staff => actor.abilities(),
        Kind::Student => actor
            .abilities()
            .filter(|ability| STUDENT_ALLOWED.has(ability)),
    };
    match actor.audience() {
        Audience::Console => held,
        Audience::App => {
            held.filter(|ability| !ability.console() && ability.level() != Level::Unit)
        }
    }
}

/// The abilities that count on a unit, given `held`, the union of the actor's unit roles there:
/// those roles for staff (a grant a student somehow holds is ignored, ADR-0037, ADR-0094), and in
/// the console also whatever a unit role could give that the institution role holds: an admin in
/// the console holds every ability on every unit (ADR-0095).
fn unit_abilities(actor: &Actor, held: Option<UnitGrant>) -> AbilitySet {
    let own = match (actor.kind(), held) {
        (Kind::Staff, Some(grant)) => grant.abilities,
        _ => AbilitySet::EMPTY,
    };
    match actor.audience() {
        Audience::Console => {
            own.union(institution_can(actor).filter(|ability| unit::UNIT_CARRIED.has(ability)))
        }
        Audience::App => own,
    }
}

/// The grant the actor holds on `unit_id`, given `held`, the union of their unit roles there: an
/// admin in the console holds every ability on every unit, a student none (ADR-0037, ADR-0094),
/// anyone else what their roles give them, an admin in the app included (ADR-0095).
pub fn effective_unit_grant(
    actor: &Actor,
    unit_id: Uuid,
    held: Option<UnitGrant>,
) -> Option<UnitGrant> {
    let abilities = unit_abilities(actor, held);
    (!abilities.is_empty()).then_some(UnitGrant { unit_id, abilities })
}

/// The course role as it counts for `actor`: a student's role that holds anything a student may
/// not is ignored as a whole (ADR-0004, ADR-0037).
fn visible_role(actor: &Actor, access: CourseAccess) -> Option<CourseRole> {
    access
        .role
        .filter(|role| actor.kind() == Kind::Staff || role.abilities().is_subset(STUDENT_ALLOWED))
}

/// What the actor holds in a course: their role, ownership, the unit grant and the institution.
/// Ownership and the unit grant are staff's only. `own_row` is set when the question is about the
/// actor's own roster row, which a unit grant alone never reaches (ADR-0094).
fn course_held(actor: &Actor, access: CourseAccess, own_row: bool) -> AbilitySet {
    let staff = actor.kind() == Kind::Staff;
    let mut held = visible_role(actor, access).map_or(AbilitySet::EMPTY, CourseRole::abilities);
    if staff && access.is_owner {
        held = held.union(COURSE_OWNER);
    }
    if staff && !own_row {
        held = held.union(
            access
                .unit_grant
                .map_or(AbilitySet::EMPTY, |grant| grant.abilities),
        );
    }
    held.union(institution_can(actor))
}

/// How an actor reached a course without being on it (ADR-0094).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Admin,
    Unit,
}
text_enum!(Via { Admin => "admin", Unit => "unit" });

/// How the actor reached the course without being its staff, or `None` when they are its owner,
/// teacher or assistant. Every change made this way is audited: the course does not show who made
/// it. A grantee who is a student of the course acts through the grant, so they count as `Unit`.
pub fn implicit_access(actor: &Actor, access: CourseAccess) -> Option<Via> {
    if institution_can(actor)
        .iter()
        .any(|ability| ability.level() == Level::Course)
    {
        return Some(Via::Admin);
    }
    let on_staff = access.is_owner
        || visible_role(actor, access)
            .is_some_and(|role| role.abilities().has(Ability::CourseView));
    (actor.kind() == Kind::Staff && access.unit_grant.is_some() && !on_staff).then_some(Via::Unit)
}

/// The course-level actions the actor may take, for the web app (ADR-0094).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CourseCan {
    pub view_grades: bool,
    pub edit_content: bool,
    pub grade: bool,
    pub manage_roster: bool,
    pub manage_course: bool,
    pub manage_progress: bool,
    pub manage_final_grades: bool,
}

/// What the actor may do in the course, each answered by [`authorize`] as the API would: an
/// archived course reads as `false` for a write.
pub fn course_can(actor: &Actor, access: CourseAccess) -> CourseCan {
    let can = |action| authorize(actor, action).is_ok();
    CourseCan {
        view_grades: can(Action::ViewGradebook(access)),
        edit_content: can(Action::EditContent(access)),
        grade: can(Action::GradeAssignment(access)),
        manage_roster: can(Action::ChangeRoster(access)),
        manage_course: can(Action::EditCourse(access)),
        manage_progress: can(Action::ManageProgress(access)),
        manage_final_grades: can(Action::ManageFinalGrades(access)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AccessError {
    /// The actor may not do this.
    #[error("not allowed")]
    Denied,
    /// The actor may do this in an open course, but the course is archived (ADR-0048).
    #[error("the course is archived")]
    Archived,
    /// The user signed in with a temporary password they have not changed yet (ADR-0017): only
    /// logout, `GET /me` and the change of the password are open to them.
    #[error("the password must be changed first")]
    PasswordChangeRequired,
}

impl From<AccessError> for ApiError {
    fn from(error: AccessError) -> Self {
        match error {
            AccessError::Denied => Self::Forbidden("not allowed"),
            AccessError::Archived => Self::Conflict("the course is archived"),
            AccessError::PasswordChangeRequired => {
                Self::Forbidden("the password must be changed first")
            }
        }
    }
}

/// Allows or denies `action`. The match has no wildcard: a new action does not compile
/// until someone decides who may do it.
pub fn authorize(actor: &Actor, action: Action) -> Result<(), AccessError> {
    // Administration (ADR-0095) is an ability that counts only in a console session: configuration,
    // people and the structure of units. An admin's session in the app still reads and edits any
    // course, because that is course work, not administration, and `institution_can` keeps
    // its course abilities there. A new action names the ability it needs.
    let institution = institution_can(actor);
    let in_course = |access: CourseAccess| course_held(actor, access, false);
    let learner = |access: CourseAccess| {
        in_course(access).has(Ability::CourseLearn) && access.status.is_open_to_students()
    };
    let allowed = match action {
        Action::ManageOwnAccount => true,
        Action::Module { roles, .. } => {
            roles.contains(&contract_role(actor.kind(), actor.abilities()))
        }
        Action::ManageUsers => institution.has(Ability::PeopleManage),
        Action::ViewInstitutionSettings => institution.has(Ability::SettingsView),
        Action::ManageAppDownloads => institution.has(Ability::AppDownloadsManage),
        Action::ViewAdminReports => institution.has(Ability::ReportsView),
        Action::ManageTerms => institution.has(Ability::TermsManage),
        Action::ManageGroups => institution.has(Ability::GroupsManage),
        Action::ViewGroups => institution.has(Ability::GroupsView),
        Action::ViewPlugins => institution.has(Ability::PluginsView),
        Action::ManagePlugins => institution.has(Ability::PluginsManage),
        Action::ViewMail => institution.has(Ability::MailView),
        Action::ManageMail => institution.has(Ability::MailManage),
        Action::ManageUnitRoleAbilities => institution.has(Ability::RolesDefine),
        Action::ViewAllCourses => institution.has(Ability::CoursesViewAll),
        Action::ViewTerms => true,
        Action::CreateCourse => institution.has(Ability::CoursesCreate),
        Action::ViewOwnCourses => true,
        Action::ViewEditorProfiles => true,
        Action::ViewOwnUnits => true,
        Action::ViewUnit(grant) => unit_abilities(actor, grant).has(Ability::UnitsView),
        Action::ManageUnitCourses(grant) => {
            unit_abilities(actor, grant).has(Ability::UnitsManageCourses)
        }
        Action::ManageUnits(grant) => unit_abilities(actor, grant).has(Ability::UnitsManage),
        Action::ViewCourse(access) => in_course(access).has(Ability::CourseView) || learner(access),
        Action::PublishCourse(access) | Action::ArchiveCourse(access) => {
            in_course(access).has(Ability::CoursePublish)
        }
        Action::LinkGroups(access) | Action::ChangeGroupLinks(access) => {
            in_course(access).has(Ability::CourseLinkGroups)
        }
        Action::ManageMembership {
            access,
            role,
            target_is_actor,
        } => {
            let needed = match role {
                CourseRole::Student => Ability::RosterManage,
                CourseRole::Teacher | CourseRole::Assistant => Ability::RosterManageStaff,
            };
            // A permission that comes only from the grant never reaches the actor's own row.
            course_held(actor, access, target_is_actor).has(needed)
        }
        Action::DeleteCourse(access) | Action::TransferOwnership(access) => {
            in_course(access).has(Ability::CourseDelete)
        }
        Action::ManageContent(access) => in_course(access).has(Ability::CourseView),
        Action::EditContent(access) => in_course(access).has(Ability::ContentEdit),
        Action::GradeAssignment(access)
        | Action::PublishGrades(access)
        | Action::ManageGradebook(access) => in_course(access).has(Ability::GradesManage),
        Action::ViewGradebook(access)
        | Action::ViewSubmissions(access)
        | Action::ViewProgress(access)
        | Action::ViewFinalGrades(access) => in_course(access).has(Ability::GradesView),
        Action::ManageFinalGrades(access) => in_course(access).has(Ability::FinalGradesManage),
        Action::ManageProgress(access) => in_course(access).has(Ability::ProgressManage),
        Action::ManageRoster(access) | Action::ChangeRoster(access) => {
            in_course(access).has(Ability::RosterManage)
        }
        Action::EditCourse(access) => in_course(access).has(Ability::CourseEdit),
        Action::ViewFormerGrades { has_rows } | Action::ViewFormerFinalGrades { has_rows } => {
            has_rows
        }
        Action::ViewOwnGrades(access)
        | Action::SubmitWork(access)
        | Action::MarkDone(access)
        | Action::ViewOwnSubmission(access)
        | Action::ViewOwnProgress(access)
        | Action::ViewOwnFinalGrades(access) => learner(access),
        Action::ViewContent {
            access,
            module,
            submodule,
            item,
            at,
        } => {
            in_course(access).has(Ability::CourseView)
                || (learner(access)
                    && [Some(module), submodule, item]
                        .into_iter()
                        .flatten()
                        .all(|release| release.is_open_at(at)))
        }
    };
    if !allowed {
        return Err(AccessError::Denied);
    }
    // Decided after the permission, so someone who may not do this is not told about the status.
    if action
        .written_course()
        .is_some_and(|access| access.status == CourseStatus::Archived)
    {
        return Err(AccessError::Archived);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
