use std::fmt;

use chrono::{DateTime, Utc};
use garde::Validate;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

mod admin;
mod announcements;
mod assessment;
mod courses;
mod document;
mod files;
mod gradebook;
mod groups;
mod home;
mod items;
mod mail;
mod org;
mod plugins;
mod roles;
mod rules;

pub use admin::*;
pub use announcements::*;
pub use assessment::*;
pub use courses::*;
pub use document::*;
pub use files::*;
pub use gradebook::*;
pub use groups::*;
pub use home::*;
pub use items::*;
pub use mail::*;
pub use org::*;
pub use plugins::*;
pub use roles::*;
pub use rules::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HealthResponse {
    pub status: String,
    pub database: String,
    /// The release of the server binary. `vumlo-cli doctor` compares it with its own.
    pub version: String,
    /// The optional modules compiled into the server, enabled or not.
    pub modules: Vec<String>,
}

/// The optional modules that are on (ADR-0066).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MetaResponse {
    /// Enabled modules, each after the ones it requires.
    pub modules: Vec<ModuleMeta>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ModuleMeta {
    pub id: String,
    pub version: String,
}

/// One rejected field of a `422` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FieldError {
    pub field: String,
    pub message: String,
}

/// RFC 9457 Problem Details (`application/problem+json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProblemDetails {
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Per-field validation failures (ADR-0018).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FieldError>,
}

/// What a person is (ADR-0101): a student or a member of staff. It caps what roles they may hold; what
/// they may do is their roles, and `Me.can` tells it for the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Student,
    Staff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum UserStatus {
    Active,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum SessionKind {
    Web,
    App,
    Cli,
    Pat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum LoginClient {
    /// The session token is delivered as an HttpOnly cookie.
    Web,
    /// The session token is returned in the response body, for use as a bearer token.
    App,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub name: String,
    pub surname: String,
    pub kind: Kind,
    /// The ids of the institution roles the person holds, sorted; the catalog (`GET /roles`) names them.
    pub roles: Vec<Uuid>,
    pub status: UserStatus,
    pub must_change_password: bool,
    pub created_at: DateTime<Utc>,
}

/// The signed-in person, and what counts for them in this session (ADR-0101).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Me {
    #[serde(flatten)]
    pub user: User,
    /// The institution abilities that count in this session, by name (`courses.view_all`). An
    /// administrator's app session holds the course abilities and none of the console's. A screen
    /// decides by these, never by a role name.
    pub can: Vec<String>,
    /// May the person open the admin console (they hold at least one console ability)? True in an
    /// app session too: it is what the console link asks.
    pub console: bool,
}

#[derive(Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct LoginRequest {
    #[garde(length(min = 1, max = 254))]
    pub email: String,
    #[garde(length(min = 1, max = 1024))]
    pub password: String,
    #[garde(skip)]
    pub client: LoginClient,
}

impl fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginRequest")
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}

/// Sign-in to the admin console (ADR-0095): an administrator's email and password. The session
/// is delivered as the `vumlo_console` cookie.
#[derive(Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ConsoleLoginRequest {
    #[garde(length(min = 1, max = 254))]
    pub email: String,
    #[garde(length(min = 1, max = 1024))]
    pub password: String,
}

impl fmt::Debug for ConsoleLoginRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConsoleLoginRequest")
            .finish_non_exhaustive()
    }
}

/// Response to a login with `client = app`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AppLoginResponse {
    pub token: String,
    pub expires_at: DateTime<Utc>,
    pub user: User,
}

impl fmt::Debug for AppLoginResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppLoginResponse")
            .field("expires_at", &self.expires_at)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

/// `client = web` returns the user (the token is in the cookie); `client = app` returns the token too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum LoginResponse {
    App(AppLoginResponse),
    Web(User),
}

/// Self-registration (ADR-0046). The account is created as a `student` and cannot log in until the
/// address is verified and a password is chosen (ADR-0067).
#[derive(Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct RegisterRequest {
    #[garde(length(chars, min = 1, max = 100))]
    pub name: String,
    #[garde(length(chars, min = 1, max = 100))]
    pub surname: String,
    /// Its domain must be one the institution allows.
    #[garde(length(min = 1, max = 254))]
    pub email: String,
    /// Ignored, and accepted only so that an older client keeps working: the password is chosen when the
    /// address is verified (ADR-0067).
    #[garde(inner(length(max = 1024)))]
    pub password: Option<String>,
}

impl fmt::Debug for RegisterRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisterRequest").finish_non_exhaustive()
    }
}

/// The token from the verification mail and the password the owner of the address chooses (ADR-0067).
#[derive(Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct VerifyEmailRequest {
    #[garde(length(min = 1, max = 200))]
    pub token: String,
    /// The password of the account. It must meet the policy; without it the request is `422` and the
    /// link stays usable.
    #[garde(inner(length(max = 1024)))]
    pub password: Option<String>,
}

impl fmt::Debug for VerifyEmailRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerifyEmailRequest").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct PasswordResetRequest {
    #[garde(length(min = 1, max = 254))]
    pub email: String,
}

/// The token from the reset mail and the password to set.
#[derive(Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct PasswordResetConfirmRequest {
    #[garde(length(min = 1, max = 200))]
    pub token: String,
    #[garde(length(max = 1024))]
    pub new_password: String,
}

impl fmt::Debug for PasswordResetConfirmRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasswordResetConfirmRequest")
            .finish_non_exhaustive()
    }
}

/// Starts sign-in with Google (ADR-0047).
#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate, ToSchema)]
pub struct GoogleStartRequest {
    /// An address to pre-fill on Google's page.
    #[garde(inner(length(max = 254)))]
    pub login_hint: Option<String>,
    /// From a native app (ADR-0062): the SHA-256 of a secret the app keeps, as 64 lowercase hex characters.
    /// The attempt is then tied to the app, not to a browser, and ends in a `handoff` for the app.
    #[garde(inner(length(min = 64, max = 64)))]
    pub app_challenge: Option<String>,
}

/// Where to send the browser for Google's consent screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct GoogleStartResponse {
    pub authorization_url: String,
}

/// The end of a native app's sign-in with Google (ADR-0062): a code for the app, good once for a minute.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct GoogleHandoffResponse {
    pub handoff: String,
}

impl fmt::Debug for GoogleHandoffResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GoogleHandoffResponse")
            .finish_non_exhaustive()
    }
}

/// A sign-in with Google ends with a web session, or, when a native app started it, with a handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum GoogleCallbackResponse {
    Handoff(GoogleHandoffResponse),
    Web(User),
}

/// The app trades the handoff and its secret for a session (ADR-0062).
#[derive(Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct AppExchangeRequest {
    #[garde(length(min = 1, max = 128))]
    pub code: String,
    /// The secret whose SHA-256 the app gave to `start`, 32 to 128 characters.
    #[garde(length(min = 32, max = 128))]
    pub verifier: String,
}

impl fmt::Debug for AppExchangeRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppExchangeRequest").finish_non_exhaustive()
    }
}

/// What Google sent back to the web app's callback page.
#[derive(Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct GoogleCallbackRequest {
    #[garde(length(min = 1, max = 2048))]
    pub code: String,
    #[garde(length(min = 1, max = 512))]
    pub state: String,
}

impl fmt::Debug for GoogleCallbackRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GoogleCallbackRequest")
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ChangePasswordRequest {
    #[garde(length(min = 1, max = 1024))]
    pub current_password: String,
    #[garde(length(max = 1024))]
    pub new_password: String,
}

impl fmt::Debug for ChangePasswordRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChangePasswordRequest")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Session {
    pub id: Uuid,
    pub kind: SessionKind,
    pub name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    /// True for the session that made this request.
    pub current: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CreateUserRequest {
    #[garde(length(min = 1, max = 254))]
    pub email: String,
    #[garde(length(chars, min = 1, max = 100))]
    pub name: String,
    #[garde(length(chars, min = 1, max = 100))]
    pub surname: String,
    #[garde(skip)]
    pub kind: Kind,
    /// The institution roles the person holds from the start, by id; none by default.
    #[serde(default)]
    #[garde(length(max = 16))]
    pub roles: Vec<Uuid>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CreateUserResponse {
    pub user: User,
    /// Shown once. The user must change it at first login.
    pub temporary_password: String,
}

impl fmt::Debug for CreateUserResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateUserResponse")
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TemporaryPasswordResponse {
    /// Shown once. The user must change it at next login.
    pub temporary_password: String,
}

impl fmt::Debug for TemporaryPasswordResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TemporaryPasswordResponse")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate, ToSchema)]
pub struct UpdateUserRequest {
    #[garde(inner(length(chars, min = 1, max = 100)))]
    pub name: Option<String>,
    #[garde(inner(length(chars, min = 1, max = 100)))]
    pub surname: Option<String>,
    /// A change of kind that would leave a role the new kind may not hold is refused (`409`): send the
    /// roles with it.
    #[garde(skip)]
    pub kind: Option<Kind>,
    /// Replaces the institution roles the person holds. Only institution roles: a course or unit role
    /// is `422`.
    #[garde(inner(length(max = 16)))]
    pub roles: Option<Vec<Uuid>>,
    #[garde(skip)]
    pub status: Option<UserStatus>,
}

/// Cursor pagination (ADR-0018). The cursor is opaque: pass back `next_cursor` unchanged.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PageQuery {
    #[garde(inner(length(min = 1, max = 100)))]
    pub cursor: Option<String>,
    /// Page size, 1 to 100 (default 50).
    #[garde(inner(range(min = 1, max = 100)))]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListUsersQuery {
    #[garde(skip)]
    pub kind: Option<Kind>,
    /// Only people who hold this institution role.
    #[garde(skip)]
    pub role_id: Option<Uuid>,
    #[garde(skip)]
    pub status: Option<UserStatus>,
    /// Case-insensitive substring of the email.
    #[garde(inner(length(min = 1, max = 254)))]
    pub email: Option<String>,
    #[garde(inner(length(min = 1, max = 100)))]
    pub cursor: Option<String>,
    /// Page size, 1 to 100 (default 50).
    #[garde(inner(range(min = 1, max = 100)))]
    pub limit: Option<u32>,
}

/// Filters and cursor for the list of every course of the institution, newest first.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AllCoursesQuery {
    /// Only the courses of this term.
    #[garde(skip)]
    pub term_id: Option<Uuid>,
    /// Only the courses in this status.
    #[garde(skip)]
    pub status: Option<CourseStatus>,
    /// Case-insensitive substring of the code, the title, or the owner's name or surname.
    #[garde(inner(length(min = 1, max = 100)))]
    pub q: Option<String>,
    #[garde(inner(length(min = 1, max = 100)))]
    pub cursor: Option<String>,
    /// Page size, 1 to 100 (default 50).
    #[garde(inner(range(min = 1, max = 100)))]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Pass as `cursor` to get the next page; `null` on the last page.
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum CourseKind {
    Regular,
    Template,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum CourseStatus {
    /// Visible to staff and admins only.
    Draft,
    Published,
    Archived,
}

/// A user's role inside one course. The owner is a `teacher` flagged `is_owner`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum CourseRole {
    Teacher,
    Assistant,
    Student,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Course {
    pub id: Uuid,
    pub kind: CourseKind,
    pub title: String,
    pub status: CourseStatus,
    pub owner_id: Uuid,
    /// The term the course belongs to, if any (ADR-0032).
    pub term_id: Option<Uuid>,
    /// The org unit the course sits in, if any (ADR-0094).
    pub unit_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

/// What the caller may do in one course, answered by the rules in `access` from how they reached
/// it (ADR-0094). The web app reads this instead of guessing from a course role: someone who
/// reaches a course through a unit has none. An archived course reads `false` for every write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CourseCan {
    pub view_grades: bool,
    pub edit_content: bool,
    pub grade: bool,
    pub manage_roster: bool,
    pub manage_course: bool,
    pub manage_progress: bool,
    pub manage_final_grades: bool,
}

/// A course with what the caller may do in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CourseDetail {
    #[serde(flatten)]
    pub course: Course,
    pub can: CourseCan,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CreateCourseRequest {
    #[garde(length(chars, min = 1, max = 200))]
    pub title: String,
    /// An existing term; an unknown one is a `422` on this field.
    #[serde(default)]
    #[garde(skip)]
    pub term_id: Option<Uuid>,
    /// An existing unit to create the course in; needs `manage_courses` on it. An unknown one is a
    /// `422` on this field.
    #[serde(default)]
    #[garde(skip)]
    pub unit_id: Option<Uuid>,
}

/// Puts a course into a unit, or takes it out with `null`.
#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct SetCourseUnitRequest {
    /// The unit, or `null` for none. Required: a body without it is a 422, never a silent clear.
    // `Some(None)` is `null`; the outer `None` (absent) is refused by `garde(required)`.
    #[serde(default, deserialize_with = "org::present")]
    #[schema(required = true, value_type = Option<Uuid>)]
    #[garde(required)]
    pub unit_id: Option<Option<Uuid>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct PutMemberRequest {
    #[garde(skip)]
    pub role: CourseRole,
}

/// The new owner of a course (ADR-0037): an active teacher or admin.
#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct TransferOwnershipRequest {
    #[garde(skip)]
    pub user_id: Uuid,
}

/// One member of a course. Only ids: names and emails are fetched through the user endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Membership {
    pub course_id: Uuid,
    pub user_id: Uuid,
    pub role: CourseRole,
    pub is_owner: bool,
    /// `direct` for a membership written on the course, `group` for a student who comes from a
    /// linked group or subgroup (ADR-0033).
    pub source: MemberSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ContentStatus {
    /// Visible to staff and admins only.
    Draft,
    Published,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    /// An item with no points: a lecture, a shared file. Its type says which (`Item.type`).
    Resource,
    /// An item with points, a deadline and a gradebook column; its type is the type of the
    /// assignment.
    Assignment,
}

/// How a student completes an item (ADR-0099).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CompletionPolicyKind {
    /// Never completed and not tracked for completion.
    None,
    /// The student marks it done by hand.
    Marked,
    /// A submission or a grade completes it.
    Submitted,
    /// Only a grade completes it.
    Graded,
    /// A published score of at least `points` completes it.
    ScoreAtLeast,
}

/// The completion policy of an item (ADR-0099).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CompletionPolicyDto {
    pub kind: CompletionPolicyKind,
    /// Threshold score as a decimal string; present only when `kind` is `score_at_least`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<String>,
}

/// A top-level module or a sub-module (ADR-0020).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Module {
    pub id: Uuid,
    pub course_id: Uuid,
    /// `null` for a top-level module.
    pub parent_id: Option<Uuid>,
    /// Starts at 1, among the siblings with the same parent. Gaps are possible.
    pub position: i32,
    pub title: String,
    pub status: ContentStatus,
    /// Students see the module only from this moment on.
    pub publish_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Staff only (ADR-0092): the rule that locks the module and what is in it. Absent when it has
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_rule: Option<AccessRule>,
    /// Students only (ADR-0092): where they stand on the module.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<Standing>,
}

/// The assignment part of an item of kind `assignment` (ADR-0021).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Assignment {
    /// Settings of the type; an empty object for `no_submission`, the editor narrowing for `text`,
    /// the questions for a `quiz` (ADR-0050), the fields for a `form` (ADR-0051) and
    /// `{max_files?, accept?}` for a `file` (ADR-0069). A student
    /// never receives the answer key of a quiz. A form's fields carry the read-only facts
    /// `has_answers` and, on the options of an exclusive field, `taken` and `taken_by`.
    #[schema(value_type = Object)]
    pub config: Map<String, Value>,
    /// A decimal string with exactly two decimals, e.g. `"20.00"`.
    pub max_points: String,
    /// Extra credit: outside the sum that the `hundred` grading scale limits (ADR-0022).
    pub is_bonus: bool,
    /// The deadline (ADR-0035). `null` when there is none, and always `null` for a type that takes
    /// no submissions.
    pub due_at: Option<DateTime<Utc>>,
    /// What happens to a draft at `due_at`; set exactly when `due_at` is.
    pub on_deadline: Option<OnDeadline>,
    /// Whether work is taken after `due_at`; set exactly when `due_at` is.
    pub accept_late: Option<bool>,
    /// The end of the late window; `null` means never. Only with `accept_late: true`.
    pub late_until: Option<DateTime<Utc>>,
    /// The most attempts a student may submit; `null` means no limit.
    pub max_attempts: Option<i32>,
    /// The day an in-class (`no_submission`) assignment takes place, `YYYY-MM-DD` (ADR-0049);
    /// `null` for any other type.
    pub class_on: Option<chrono::NaiveDate>,
}

/// What the course tree shows of an assignment: everything but `config`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AssignmentSummary {
    /// A decimal string with exactly two decimals, e.g. `"20.00"`.
    pub max_points: String,
    pub is_bonus: bool,
    pub due_at: Option<DateTime<Utc>>,
    pub on_deadline: Option<OnDeadline>,
    pub accept_late: Option<bool>,
    pub late_until: Option<DateTime<Utc>>,
    pub max_attempts: Option<i32>,
}

/// A `text` item, an assignment or a `file` item. `body` is a JSON object; for an assignment it holds
/// the instructions, for a `file` item `{file_id?, description?}`: the uploaded file (absent while
/// the item is a draft without one) and a document that describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Item {
    pub id: Uuid,
    pub module_id: Uuid,
    pub course_id: Uuid,
    pub position: i32,
    pub kind: ItemKind,
    /// The id of the activity type of the item (ADR-0098): `lecture`, `shared_file`, `link`, or the
    /// type of its assignment (`text`, `no_submission`, `quiz`, `form`, `file`).
    #[serde(rename = "type")]
    pub item_type: String,
    /// `true` when the module that provides the type of this item is not enabled (ADR-0098). The
    /// body is then empty (and so is the assignment's `config`), nothing can be written to the
    /// item, and the client shows it as unavailable. Absent when `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unavailable: bool,
    pub title: String,
    /// A block document (ADR-0025) for a lecture and an assignment, `{file_id?, description?}`
    /// for a shared file, `{url?, description?}` for a link. The server returns the stored body as
    /// is.
    #[schema(value_type = Document)]
    pub body: Map<String, Value>,
    pub status: ContentStatus,
    pub publish_at: Option<DateTime<Utc>>,
    pub completion_policy: CompletionPolicyDto,
    /// Present for items of kind `assignment`, absent for a resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignment: Option<Assignment>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Staff only (ADR-0092): the rule that locks the item. Absent when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_rule: Option<AccessRule>,
    /// Students only (ADR-0092): where they stand. While `standing.locked` is not empty, `body` is
    /// empty and so is the assignment's `config`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<Standing>,
}

/// An item in the course tree: everything but the body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ItemSummary {
    pub id: Uuid,
    pub kind: ItemKind,
    /// The id of the activity type of the item (ADR-0098).
    #[serde(rename = "type")]
    pub item_type: String,
    /// `true` when the module that provides the type is not enabled. Absent when `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unavailable: bool,
    pub title: String,
    pub status: ContentStatus,
    pub publish_at: Option<DateTime<Utc>>,
    pub position: i32,
    pub completion_policy: CompletionPolicyDto,
    /// Present for items of kind `assignment`, absent for a resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignment: Option<AssignmentSummary>,
    /// Staff only (ADR-0092): the rule that locks the item. Absent when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_rule: Option<AccessRule>,
    /// Students only (ADR-0092): where they stand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<Standing>,
}

/// A sub-module with its items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ContentSubModule {
    #[serde(flatten)]
    pub module: Module,
    pub items: Vec<ItemSummary>,
}

/// A top-level module with its sub-modules and its direct items. Both lists are in position
/// order; clients show sub-modules first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ContentModule {
    #[serde(flatten)]
    pub module: Module,
    pub submodules: Vec<ContentSubModule>,
    pub items: Vec<ItemSummary>,
}

/// The whole content of a course as the caller may see it. Not paged: a course tree is bounded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ContentTree {
    pub modules: Vec<ContentModule>,
}

/// Absent field -> `None` (leave as is); `null` -> `Some(None)` (clear); a value -> `Some(Some)`.
fn set_or_clear<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CreateModuleRequest {
    #[garde(length(chars, min = 1, max = 200))]
    pub title: String,
    /// A top-level module of this course, to create a sub-module. Omit for a top-level module.
    #[garde(skip)]
    pub parent_id: Option<Uuid>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate, ToSchema)]
pub struct UpdateModuleRequest {
    #[garde(inner(length(chars, min = 1, max = 200)))]
    pub title: Option<String>,
    /// Omit to keep, `null` to clear, a timestamp to set.
    #[serde(default, deserialize_with = "set_or_clear")]
    #[schema(value_type = Option<DateTime<Utc>>)]
    #[garde(skip)]
    pub publish_at: Option<Option<DateTime<Utc>>>,
    /// Omit to keep the rule, `null` to remove it, a rule to replace it (ADR-0092).
    #[serde(default, deserialize_with = "set_or_clear")]
    #[schema(value_type = Option<AccessRule>)]
    #[garde(skip)]
    pub access_rule: Option<Option<AccessRule>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct PublishModuleRequest {
    /// Required. `true` also publishes the module's sub-modules and every draft item below it.
    #[garde(skip)]
    pub cascade: bool,
}

/// The complete ordered list of one sequence: the top-level modules, or the sub-modules of one
/// parent.
#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ReorderModulesRequest {
    /// `null` or absent: reorder the top-level modules. Otherwise the sub-modules of that module.
    #[serde(default)]
    #[garde(skip)]
    pub parent_id: Option<Uuid>,
    #[garde(skip)]
    pub ids: Vec<Uuid>,
}

/// The complete ordered list of the items of one module.
#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct ReorderItemsRequest {
    #[garde(skip)]
    pub ids: Vec<Uuid>,
}

/// A point value is a decimal string. Anything else that is not a string is turned into the
/// empty string, which the server rejects on the field with a fixed message: serde's own message
/// would echo the value, and the field would be lost.
fn points_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::String(text) => text,
        _ => String::new(),
    })
}

/// Like [`points_text`], but `null` means absent, as in the other PATCH fields.
fn optional_points_text<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Null => None,
        Value::String(text) => Some(text),
        _ => Some(String::new()),
    })
}

/// The assignment part of a new item of kind `assignment` (ADR-0021).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct NewAssignment {
    /// The assignment type: `text`, `no_submission`, `quiz`, `form` or `file`.
    #[serde(rename = "type", default)]
    pub assignment_type: String,
    /// Settings of the type, a JSON object. Defaults to `{}`; `no_submission` has none, a `quiz`
    /// needs its questions (ADR-0050), a `form` its fields (ADR-0051) and a `file`
    /// takes `{max_files?: 1..=20, accept?: [".pdf", ...]}` (ADR-0069).
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    pub config: Option<Map<String, Value>>,
    /// A decimal string with at most two decimals, greater than 0 and at most 9999.99, e.g.
    /// `"20"`, `"7.5"` or `"20.00"`. A JSON number is rejected.
    #[serde(default, deserialize_with = "points_text")]
    pub max_points: String,
    /// Extra credit, outside the sum that the `hundred` grading scale limits. Defaults to `false`.
    #[serde(default)]
    pub is_bonus: bool,
    /// The deadline (ADR-0035). With it, `on_deadline` and `accept_late` are required; without it
    /// neither may be set. Not allowed for `no_submission`.
    #[serde(default)]
    pub due_at: Option<DateTime<Utc>>,
    /// `keep_draft` or `auto_submit` (the latter takes effect with the background worker).
    #[serde(default)]
    pub on_deadline: Option<String>,
    #[serde(default)]
    pub accept_late: Option<bool>,
    /// The end of the late window; omit for no end. Needs `accept_late: true` and must be after
    /// `due_at`.
    #[serde(default)]
    pub late_until: Option<DateTime<Utc>>,
    /// At least 1; omit for unlimited attempts.
    #[serde(default)]
    pub max_attempts: Option<i64>,
    /// The day an in-class assignment takes place, `YYYY-MM-DD` (ADR-0049). Only for
    /// `no_submission`.
    #[serde(default)]
    pub class_on: Option<chrono::NaiveDate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CreateItemRequest {
    /// The type of a resource: `lecture` (the default), `shared_file`, `link`, or any other
    /// registered type that has no points. Not allowed with an `assignment` object: the item is then
    /// of the type of that assignment.
    #[serde(default, rename = "type")]
    #[garde(skip)]
    pub item_type: Option<String>,
    #[garde(length(chars, min = 1, max = 200))]
    pub title: String,
    /// A block document (ADR-0025). Defaults to the empty document. For an assignment it is the
    /// description. For a shared file it is `{file_id?, description?}` and defaults to `{}`: the
    /// file is uploaded (`POST /files?for=item:{id}`) once the item exists and named with
    /// `PATCH /items/{id}`. It is read as a JSON value so that a rejection can name the path.
    #[serde(default)]
    #[schema(value_type = Option<Document>)]
    #[garde(skip)]
    pub body: Option<Value>,
    /// Required for a type that has points, not allowed for a resource.
    #[serde(default)]
    #[garde(skip)]
    pub assignment: Option<NewAssignment>,
    /// What makes this item complete for a student (ADR-0099). Omit for the type's default.
    #[serde(default)]
    #[garde(skip)]
    pub completion_policy: Option<CompletionPolicyDto>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate, ToSchema)]
pub struct UpdateItemRequest {
    #[garde(inner(length(chars, min = 1, max = 200)))]
    pub title: Option<String>,
    /// A block document that replaces the body (`{file_id?, description?}` for a `file` item). Omit
    /// (or send `null`) to keep it.
    #[schema(value_type = Option<Document>)]
    #[garde(skip)]
    pub body: Option<Value>,
    /// Omit to keep, `null` to clear, a timestamp to set.
    #[serde(default, deserialize_with = "set_or_clear")]
    #[schema(value_type = Option<DateTime<Utc>>)]
    #[garde(skip)]
    pub publish_at: Option<Option<DateTime<Utc>>>,
    /// Omit to keep the rule, `null` to remove it, a rule to replace it (ADR-0092).
    #[serde(default, deserialize_with = "set_or_clear")]
    #[schema(value_type = Option<AccessRule>)]
    #[garde(skip)]
    pub access_rule: Option<Option<AccessRule>>,
    /// Assignments only: replaces the config. Omit to keep it.
    #[schema(value_type = Option<Object>)]
    #[garde(skip)]
    pub config: Option<Map<String, Value>>,
    /// Assignments only: a decimal string, see `NewAssignment`. Omit to keep it.
    #[serde(default, deserialize_with = "optional_points_text")]
    #[garde(skip)]
    pub max_points: Option<String>,
    /// Assignments only. Omit to keep it.
    #[garde(skip)]
    pub is_bonus: Option<bool>,
    /// Assignments only (ADR-0035). Omit to keep, `null` to clear, a timestamp to set. The rules
    /// are checked on the resulting settings: to remove a deadline send `due_at`, `on_deadline`
    /// and `accept_late` as `null` together.
    #[serde(default, deserialize_with = "set_or_clear")]
    #[schema(value_type = Option<DateTime<Utc>>)]
    #[garde(skip)]
    pub due_at: Option<Option<DateTime<Utc>>>,
    /// Assignments only. Omit to keep, `null` to clear, `keep_draft` or `auto_submit` to set.
    #[serde(default, deserialize_with = "set_or_clear")]
    #[schema(value_type = Option<String>)]
    #[garde(skip)]
    pub on_deadline: Option<Option<String>>,
    /// Assignments only. Omit to keep, `null` to clear.
    #[serde(default, deserialize_with = "set_or_clear")]
    #[schema(value_type = Option<bool>)]
    #[garde(skip)]
    pub accept_late: Option<Option<bool>>,
    /// Assignments only. Omit to keep, `null` to clear.
    #[serde(default, deserialize_with = "set_or_clear")]
    #[schema(value_type = Option<DateTime<Utc>>)]
    #[garde(skip)]
    pub late_until: Option<Option<DateTime<Utc>>>,
    /// Assignments only. Omit to keep, `null` for unlimited attempts, a number of at least 1 to set.
    #[serde(default, deserialize_with = "set_or_clear")]
    #[schema(value_type = Option<i64>)]
    #[garde(skip)]
    pub max_attempts: Option<Option<i64>>,
    /// `no_submission` assignments only (ADR-0049). Omit to keep, `null` to clear, a day
    /// (`YYYY-MM-DD`) to set.
    #[serde(default, deserialize_with = "set_or_clear")]
    #[schema(value_type = Option<chrono::NaiveDate>)]
    #[garde(skip)]
    pub class_on: Option<Option<chrono::NaiveDate>>,
    /// What makes this item complete for a student (ADR-0099). Omit (or send `null`) to keep it.
    #[serde(default)]
    #[garde(skip)]
    pub completion_policy: Option<CompletionPolicyDto>,
}

/// How a course decides whether a student has completed it (ADR-0099).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CompletionMode {
    AllTracked,
    AllTrackedAndPassMark,
    Off,
}

/// A course's completion settings (ADR-0099).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CompletionSettingsDto {
    pub mode: CompletionMode,
}

/// Replaces a course's completion settings (ADR-0099).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Validate, ToSchema)]
pub struct UpdateCompletionSettingsRequest {
    #[garde(skip)]
    pub mode: CompletionMode,
}

/// A student's own progress in one course (ADR-0099).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MyProgress {
    pub mode: CompletionMode,
    pub completed_count: i64,
    pub total_count: i64,
    pub course_completed: bool,
    pub completed_at: Option<DateTime<Utc>>,
    /// Decimal string when `mode` is `all_tracked_and_pass_mark`; `null` otherwise.
    pub pass_mark: Option<String>,
    /// Student's published gradebook total when `mode` is `all_tracked_and_pass_mark`; `null` otherwise.
    pub current_total: Option<String>,
    /// Whether `current_total >= pass_mark` when `mode` is `all_tracked_and_pass_mark`; `null` otherwise.
    pub pass_mark_met: Option<bool>,
}

/// One visible tracked item column in the staff course progress matrix (ADR-0099).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProgressItemColumn {
    pub id: Uuid,
    pub module_id: Uuid,
    pub title: String,
    pub item_type: String,
    pub completion_policy: CompletionPolicyDto,
}

/// One student's completion state on one tracked item (ADR-0099).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProgressCell {
    pub item_id: Uuid,
    pub done: bool,
    pub completed_at: Option<DateTime<Utc>>,
}

/// One active student row in the staff course progress matrix (ADR-0099).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProgressStudentRow {
    pub student_id: Uuid,
    pub name: String,
    pub surname: String,
    pub completed_count: i64,
    pub total_count: i64,
    pub course_completed: bool,
    pub completed_at: Option<DateTime<Utc>>,
    /// Student's published gradebook total when `mode` is `all_tracked_and_pass_mark`; `null` otherwise.
    pub current_total: Option<String>,
    /// Whether `current_total >= pass_mark` when `mode` is `all_tracked_and_pass_mark`; `null` otherwise.
    pub pass_mark_met: Option<bool>,
    pub items: Vec<ProgressCell>,
}

/// The staff course progress matrix across active students and visible tracked items (ADR-0099).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CourseProgressMatrix {
    pub mode: CompletionMode,
    /// Decimal string when `mode` is `all_tracked_and_pass_mark`; `null` otherwise.
    pub pass_mark: Option<String>,
    pub items: Vec<ProgressItemColumn>,
    pub students: Vec<ProgressStudentRow>,
}

/// Completion filter for the staff course progress matrix (ADR-0099).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProgressFilterStatus {
    #[default]
    All,
    Completed,
    InProgress,
    NotStarted,
}

/// Query filters for `GET /courses/{id}/progress` (ADR-0099).
#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CourseProgressQuery {
    /// Filters students by name, surname, or email; at most 100 characters.
    #[garde(inner(length(chars, max = 100)))]
    pub q: Option<String>,
    /// Filters students by completion status (`all`, `completed`, `in_progress`, `not_started`).
    #[garde(skip)]
    pub status: Option<ProgressFilterStatus>,
}

/// How a grading period collects its marks (ADR-0100).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PeriodSourceDto {
    WholeCourse,
    Modules,
    Periods,
}

/// Non-numeric final-grade status (ADR-0100).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FinalStatusDto {
    NotAttested,
    Exempt,
    Passed,
    Failed,
}

/// Built-in period preset for school-mode courses (ADR-0100).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PeriodPresetKind {
    SchoolYear,
    SingleFinal,
}

/// What a final-grade history row records (ADR-0100).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FinalGradeActionDto {
    SaveDraft,
    ApplySuggested,
    Publish,
}

/// A course grading period (ADR-0100).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct GradingPeriodDto {
    pub id: Uuid,
    pub title: String,
    pub position: i32,
    pub source: PeriodSourceDto,
    pub module_ids: Vec<Uuid>,
    pub source_period_ids: Vec<Uuid>,
}

/// Creates a grading period in a course (ADR-0100).
#[derive(Debug, Clone, Serialize, Deserialize, Validate, ToSchema)]
pub struct CreatePeriodRequest {
    /// Period title, 1 to 100 characters after trimming.
    #[garde(length(chars, min = 1, max = 100))]
    pub title: String,
    #[garde(skip)]
    pub source: PeriodSourceDto,
    /// Top-level module IDs when `source` is `modules`.
    #[serde(default)]
    #[garde(length(max = 500))]
    pub module_ids: Vec<Uuid>,
    /// Child period IDs when `source` is `periods`.
    #[serde(default)]
    #[garde(length(max = 500))]
    pub source_period_ids: Vec<Uuid>,
}

/// Applies a one-click period preset to a course with 0 periods (ADR-0100).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Validate, ToSchema)]
pub struct ApplyPeriodPresetRequest {
    #[garde(skip)]
    pub preset: PeriodPresetKind,
}

/// Updates a grading period's title, source scope, or position (ADR-0100).
#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate, ToSchema)]
pub struct UpdatePeriodRequest {
    #[garde(inner(length(chars, min = 1, max = 100)))]
    pub title: Option<String>,
    #[garde(skip)]
    pub source: Option<PeriodSourceDto>,
    #[garde(inner(length(max = 500)))]
    pub module_ids: Option<Vec<Uuid>>,
    #[garde(inner(length(max = 500)))]
    pub source_period_ids: Option<Vec<Uuid>>,
    #[garde(inner(range(min = 0)))]
    pub position: Option<i32>,
}

/// Reorders all grading periods of a course (ADR-0100).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Validate, ToSchema)]
pub struct ReorderPeriodsRequest {
    #[garde(length(max = 500))]
    pub period_ids: Vec<Uuid>,
}

/// Computed suggestion for one `(period, student)` cell from published marks only (ADR-0100).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FinalGradeSuggestionDto {
    /// Half-up integer suggestion (`1..=12` on `twelve`, `0..=target` on `hundred`), or `null`.
    pub suggested_score: Option<String>,
    /// Unrounded 2-decimal value before half-up rounding, or `null`.
    pub raw_suggested: Option<String>,
    /// Whether `raw_suggested >= pass_mark` on `hundred` when `pass_mark` is set; `null` otherwise.
    pub passed: Option<bool>,
    /// Count of in-scope assignments or child periods with unpublished draft changes.
    pub unpublished_drafts: u32,
    /// Count of non-exempt child periods lacking a published numeric score (`periods` rollup only).
    pub missing_sources: u32,
}

/// Staff view of one `(period, student)` final-grade cell (ADR-0100). Never sent to students.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FinalGradeCellDto {
    pub period_id: Uuid,
    pub draft_score: Option<String>,
    pub draft_status: Option<FinalStatusDto>,
    pub draft_comment: Option<String>,
    pub published_score: Option<String>,
    pub published_status: Option<FinalStatusDto>,
    pub published_comment: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub has_unpublished_changes: bool,
    #[serde(flatten)]
    pub suggestion: FinalGradeSuggestionDto,
}

/// One student row on the staff final-grades board (ADR-0100).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FinalGradeBoardRowDto {
    pub user_id: Uuid,
    pub name: String,
    pub surname: String,
    #[serde(default)]
    pub former: bool,
    pub cells: Vec<FinalGradeCellDto>,
}

/// Staff final-grades board for a course (ADR-0100).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FinalGradeBoardResponse {
    pub periods: Vec<GradingPeriodDto>,
    pub grading_scale: GradingScale,
    /// Course target points on `hundred`; `null` on `twelve`.
    pub target: Option<String>,
    /// Course pass mark on `hundred` when configured; `null` otherwise.
    pub pass_mark: Option<String>,
    pub rows: Vec<FinalGradeBoardRowDto>,
    pub next_cursor: Option<String>,
}

/// Saves or clears a draft final grade for one student in one period (ADR-0100).
#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate, ToSchema)]
pub struct SaveFinalGradeRequest {
    /// Decimal string (`1..=12` integer on `twelve`, `0..=target` up to 2dp on `hundred`), or
    /// `null` to clear. A JSON number is rejected.
    #[serde(default, deserialize_with = "optional_points_text")]
    #[garde(skip)]
    pub score: Option<String>,
    #[serde(default)]
    #[garde(skip)]
    pub status: Option<FinalStatusDto>,
    /// Plain text, 1 to 4000 characters after trimming; `null` or blank clears the comment.
    #[serde(default)]
    #[garde(inner(length(chars, max = 4000)))]
    pub comment: Option<String>,
}

/// Bulk-applies system suggestions into draft cells for a period (ADR-0100).
#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate, ToSchema)]
pub struct ApplySuggestedRequest {
    /// Target active students; `null` or omitted applies to all active students.
    #[serde(default)]
    #[garde(inner(length(max = MAX_PUBLISH_STUDENTS)))]
    pub student_ids: Option<Vec<Uuid>>,
    /// When `true`, overwrites existing draft `score` or `status`. Defaults to `false`.
    #[serde(default)]
    #[garde(skip)]
    pub overwrite: bool,
}

/// Result of applying suggested final grades to draft cells (ADR-0100).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ApplySuggestedResponse {
    pub applied_count: u32,
    pub skipped_count: u32,
}

/// Publishes draft final grades for a period (ADR-0100).
#[derive(Debug, Clone, Default, Serialize, Deserialize, Validate, ToSchema)]
pub struct PublishFinalGradesRequest {
    /// Target active students; `null` or omitted publishes all active students with unpublished changes.
    #[serde(default)]
    #[garde(inner(length(max = MAX_PUBLISH_STUDENTS)))]
    pub student_ids: Option<Vec<Uuid>>,
}

/// One immutable audit/history entry for a `(period, student)` final grade (ADR-0100).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FinalGradeHistoryEntryDto {
    pub id: Uuid,
    pub action: FinalGradeActionDto,
    pub score: Option<String>,
    pub status: Option<FinalStatusDto>,
    pub comment: Option<String>,
    pub actor: Option<GradeActor>,
    pub at: DateTime<Utc>,
}

/// A student's published final grade for one period (ADR-0100). Never carries draft fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct StudentPeriodFinalGradeDto {
    pub period_id: Uuid,
    pub period_title: String,
    pub position: i32,
    pub source: PeriodSourceDto,
    pub score: Option<String>,
    pub status: Option<FinalStatusDto>,
    pub comment: Option<String>,
    pub published_at: DateTime<Utc>,
}

/// Published final grades of the caller in one course (ADR-0100).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MyCourseFinalGradesResponse {
    pub course_id: Uuid,
    pub grading_scale: GradingScale,
    pub target: Option<String>,
    pub periods: Vec<StudentPeriodFinalGradeDto>,
}

/// One course's published final grades on the student `/grades` overview (ADR-0100).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MyFinalGradesCourseEntryDto {
    pub course_id: Uuid,
    pub course_title: String,
    pub course_code: String,
    pub term_name: Option<String>,
    #[serde(default)]
    pub former: bool,
    pub grading_scale: GradingScale,
    pub target: Option<String>,
    pub periods: Vec<StudentPeriodFinalGradeDto>,
}

/// Published final grades across all open and former courses of the caller (ADR-0100).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MyFinalGradesResponse {
    pub courses: Vec<MyFinalGradesCourseEntryDto>,
}

#[cfg(test)]
mod content_tests;

#[cfg(test)]
mod progress_tests;

#[cfg(test)]
mod final_grades_tests;
