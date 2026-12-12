# Roles PR 1a: `access` Decides by Abilities Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make `access::authorize` and every public rule of `access` decide by abilities instead of role names, with no change of behaviour, no migration and no SQL change.

**Architecture:** `access` gains the vocabulary of ADR-0101 (`Kind`, `Level`, `Ability`, `AbilitySet`) and the locked role sets as constants. `Actor` carries a kind and the abilities of its institution role, a `UnitGrant` carries the abilities its unit roles give, and a course role's abilities are its locked set (`CourseRole::abilities()`). Course roles stay the closed enum, because they are locked until stage Б, so `CourseAccess`, `Action` and every caller keep their shape. One module, `access::stored`, reads today's stored institution roles and unit switches as abilities; PR 1b replaces it with the catalog. A golden test, written first on today's code, records every answer of `access` and must not change.

**Tech Stack:** Rust 2024, Axum, SQLx (untouched), `uuid`, `chrono`.

**Spec:** `docs/superpowers/specs/2026-12-11-roles-design.md` (ADR-0101; sections 5 to 9 and 12, PR 1a). Branch `feat/roles-1a-abilities` from `docs/roles-design`.

## Global Constraints

- **No change of behaviour.** The fixture `backend/crates/server/tests/golden/access.txt` is written once, in Task 1, and never rewritten. Every later task runs the golden test against it unchanged.
- **No migration, no SQL change.** `backend/.sqlx/` and `backend/migrations/` stay as they are. `cargo sqlx prepare --workspace --check -- --all-targets --all-features` passes without a new prepare.
- **No API change.** Every DTO, path and OpenAPI entry stays as it is; the unit pages keep their six switch names.
- **Ability names**, fixed here because PR 1b stores them, in this order: `people.manage`, `settings.view`, `app_downloads.manage`, `reports.view`, `terms.manage`, `groups.view`, `groups.manage`, `plugins.view`, `plugins.manage`, `mail.view`, `mail.manage`, `roles.define`, `courses.view_all`, `courses.create`, `units.view`, `units.manage`, `units.manage_courses`, `course.view`, `course.edit`, `course.publish`, `course.delete`, `course.link_groups`, `roster.manage`, `roster.manage_staff`, `content.edit`, `grades.manage`, `grades.view`, `final_grades.manage`, `progress.manage`, `course.learn`.
- **`AbilitySet` is a `u128` bitset.** Module and plugin abilities are not in it; they arrive in PR 4.
- **Course roles stay `CourseRole`** (teacher, assistant, student, all locked). `CourseAccess`, every `Action` variant and `PluginRoute` keep their fields.
- **`access::stored` is the only place that maps today's stored names to abilities** (`backend/crates/access/src/stored.rs`): an institution `Role`, and a unit switch. CLAUDE.md section 13 forbids compatibility layers, and `stored` is not one: it keeps no old behaviour beside new. It is the only reader of today's storage, and PR 1b deletes it along with that storage.
- **`Via` keeps its texts** `admin` and `unit`: they are stored in audit rows.
- **Where tests live.** Unit tests go in `foo/tests.rs` beside the file (CLAUDE.md section 12). The golden test is a `server` integration test. `server` already enables `access/testing`, and the release archive deletes `crates/server/tests/` as a whole (RELEASING.md).
- **How to build and edit.** No new dependency. Use `CARGO_BUILD_JOBS=2` and run one test target at a time (an OOM crash happened before). Change files with Edit and Write, not `sed` or scripts.
- **Where commands run.** Every command runs from `backend/`. Database tests need `docker compose up -d postgres` (from the repository root) and `DATABASE_URL=postgres://vumlo:vumlo@localhost:5432/vumlo`.

## Review Focus

1. **A student holding something they may not hold** (a teacher membership, an owner flag or a unit role) gets nothing from it: no staff powers, and no learner powers through a teacher row, as `for_actor` does today. This is pinned by the golden profiles `student/*/teacher/*`, `student/*/*/owner` and `student/…/unit:*`, and by the test in Task 3, Step 1.
2. **On an archived course**, someone who may not write is told `Denied`, never `Archived`. This is pinned by the golden codes `D` and `A` and by the test in Task 3, Step 1.
3. **An admin in an app session** works in any course, but runs neither administration nor units; in the console both. This is pinned by the golden `app` and `console` lines and by the test in Task 3, Step 1.
4. **A change made through a unit grant** is still audited with the course's `unit_id` in `meta`. `UnitGrant` keeps `unit_id`, and the tests of `events::audit_implicit` in `backend/crates/events/src/service/tests.rs` assert that field. They run unchanged in Task 3, Step 5.
5. **A stored unit switch name the code does not know** is still a decode error, as `UnitGrant::from_names` makes it today; PR 1b's "ignored" rule belongs to the catalog. This is pinned by the test in Task 2, Step 1.

---

### Task 1: The golden table of today's rules

**Files:**
- Create: `backend/crates/server/tests/access_golden.rs`
- Create (generated): `backend/crates/server/tests/golden/access.txt`

**Interfaces:**
- Consumes: today's public `access` API:
  - `Actor::for_tests_in`, `CourseAccess`, `UnitGrant::new` and `UnitGrant::full`, `UnitGrant::abilities()`;
  - `effective_unit_grant`, `authorize`, `course_can`, `implicit_access`, `implicit_course_owner`;
  - `course_role_allowed`, `group_role_allowed`, `unit_role_allowed`, `authorize_plugin_route`, `plugin_user`.
- Produces: the fixture. Task 3 changes exactly one call in `access_golden.rs`: `UnitGrant::abilities()` becomes `switches()`.

- [ ] **Step 1: Write the golden test**

The profile is plain data in types that PR 1a keeps (`Role`, `Audience`, `CourseRole`, `CourseStatus`, `UnitAbility`; import `Role` as `::common::Role`, as the other server tests do):

```rust
struct Profile { institution: Role, audience: Audience, member: Option<CourseRole>, owner: bool, status: CourseStatus, unit: Unit }
enum Unit { None, Empty, One(UnitAbility), All }   // 9 values; `held(unit)` is None, UnitGrant::new(ID, []), UnitGrant::new(ID, [s]) or UnitGrant::full(ID)
```

The unit dimension stops at single switches and all six on purpose. Every unit rule today is an OR of single switches, and the new rules are unions of sets, so both are monotone ORs.

`fn render() -> String` writes five sections, each opened by a header line that names its columns in order:

- **`[course]`**: one line per `Profile`, 3 × 2 × 4 × 2 × 3 × 9 = 1 296 lines. The `member` values are none, teacher, assistant and student. The guarded combinations are among them: a student with a teacher row, a student owner, a student with a unit role, and an admin with a row.
  - Key: `{institution}/{audience}/{member|none}/{owner|-}/{status}/unit:{none|empty|<switch>|all}`.
  - The access is `CourseAccess { role: p.member, is_owner: p.owner, status: p.status, unit_grant: held(p.unit) }`, the held grant, which `teaching` does not widen either.
  - Then one character per action: `O` is `Ok`, `D` is `Denied`, `A` is `Archived`. The columns are:
    - every course action, in `Action` order;
    - `ManageMembership` six times, for the target roles student, teacher and assistant, each with `target_is_actor` true and false;
    - `ViewContent` five times: everything open; module unpublished; submodule closed; item `publish_at` one second after `at`; item `publish_at == at`.
  - Then ` can:` and the seven `course_can` booleans as `1` or `0`.
  - Then ` via:` and `admin`, `unit` or `-` from `implicit_access`.
- **`[unit]`**: one line per institution role, audience and `Unit` (54 lines). Let `g = effective_unit_grant(&actor, ID, held(p.unit))`.
  - The codes of `ViewUnit(g)`, `ManageUnitCourses(g)` and `ManageUnits(g)`.
  - The codes of the same three actions given `held(p.unit)` directly, as `teaching` does for a course's unit.
  - Then ` list:`, and `-` when `g` is `None`, otherwise `g.abilities()` joined by `,`.
- **`[institution]`**: one line per institution role and audience (6 lines).
  - The codes of every action without a course: the console actions, `ViewAllCourses`, `CreateCourse`, `ViewTerms`, `ViewOwnCourses`, `ViewEditorProfiles`, `ViewOwnUnits`, `ManageOwnAccount`, and `ViewFormerGrades` and `ViewFormerFinalGrades` with `has_rows` true and false.
  - `Module` with `roles` of `[Admin]`, `[Teacher]`, `[Student]` and `[Teacher, Admin]`.
  - Then ` owner:` and `implicit_course_owner` as `1` or `0`, then ` plugin_user:` and the role's text.
- **`[rules]`**: `course_role_allowed` for every `Role` × `CourseRole`, and `group_role_allowed` and `unit_role_allowed` for every `Role`.
- **`[plugin_routes]`**: `authorize_plugin_route` for every `Profile` with `audience = App`, `status = Published` and `unit = None`, with the course given as `None` and as `Some`.
  - The routes have `roles` of `[Admin]`, `[Teacher, Admin]` or `[Student]`.
  - They have `course_roles` of `[]`, `[Teacher]`, `[Student]` or `[Assistant, Teacher]`.

Use one fixed `at` (`2026-01-15T12:00:00Z`) and one fixed unit `ID`, so the file is the same on every run.

```rust
#[test]
fn the_rules_of_access_are_the_recorded_ones() {
    let rendered = render();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/access.txt");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &rendered).unwrap();
    }
    let recorded = std::fs::read_to_string(&path).expect("run once with UPDATE_GOLDEN=1");
    assert!(recorded == rendered, "the rules changed; diff {} against a fresh render", path.display());
}
```

- [ ] **Step 2: Run it without the fixture to see it fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p server --test access_golden`
Expected: FAIL with `run once with UPDATE_GOLDEN=1`.

- [ ] **Step 3: Write the fixture from today's code and check it**

Run: `UPDATE_GOLDEN=1 CARGO_BUILD_JOBS=2 cargo test -p server --test access_golden`, then the same without `UPDATE_GOLDEN`.
Expected: PASS twice.

Read `access.txt` against the six spot checks below. Each must hold, or the renderer is wrong:
- `admin/app/none/-/published/unit:none`: every staff action, `ViewCourse` and `ViewContent` are `O`; the six learner actions (`ViewOwnGrades`, `SubmitWork`, `MarkDone`, `ViewOwnSubmission`, `ViewOwnProgress`, `ViewOwnFinalGrades`) are `D`, because an admin is on no roster.
- The `[institution]` admin/app line: the console actions are `D`.
- `student/app/teacher/-/published/unit:none`: every column is `D`, the learner ones too.
- `teacher/app/assistant/-/archived/unit:none`: `EditContent` is `A`, `PublishCourse` is `D`.
- `teacher/app/none/-/published/unit:manage_roster`: the membership columns are `D` with `target_is_actor` and `O` without.
- `[unit]`: admin/console lists all six switches; admin/app with `unit:none` lists `-`.

- [ ] **Step 4: Commit**

```bash
git add backend/crates/server/tests/access_golden.rs backend/crates/server/tests/golden/access.txt
git commit -m "test(access): record every answer of the rules in a golden table (ADR-0101)"
```

---

### Task 2: The vocabulary of abilities and the stored names

**Files:**
- Create: `backend/crates/common/src/kind.rs`
- Modify: `backend/crates/common/src/lib.rs` (`pub use kind::Kind;`)
- Create: `backend/crates/access/src/ability.rs`, `backend/crates/access/src/ability/tests.rs`
- Create: `backend/crates/access/src/builtin.rs`, `backend/crates/access/src/builtin/tests.rs`
- Create: `backend/crates/access/src/stored.rs`, `backend/crates/access/src/stored/tests.rs`
- Modify: `backend/crates/access/src/lib.rs`:
  - add `mod ability; mod builtin; pub mod stored;`;
  - re-export `Ability`, `AbilitySet` and `Level`, and the constants of `builtin`.

**Interfaces:**
- Produces (nothing reads them until Task 3):
  - `common::Kind { Student, Staff }`, with `text_enum!` texts `student` and `staff`.
  - `access::Level { Institution, Unit, Course }`, with texts `institution`, `unit` and `course`.
  - `access::Ability`: 30 variants, named and ordered as in the Global Constraints (`PeopleManage` is `people.manage` … `CourseLearn` is `course.learn`). `text_enum!` gives it `as_str` and `FromStr`. It has:
    - `pub const ALL: [Ability; 30]`;
    - `pub const fn level(self) -> Level`: the first 14 are `Institution`, the three `units.*` are `Unit`, the rest are `Course`;
    - `pub const fn console(self) -> bool`: true for the first 12, through `roles.define`.
  - `access::AbilitySet`: `#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]`, a newtype over `u128`; the ability's bit is `ability as u32`. It has:
    - `pub const EMPTY: Self`;
    - `pub const fn of(abilities: &[Ability]) -> Self`;
    - `pub const fn has(self, ability: Ability) -> bool`;
    - `pub const fn union(self, other: Self) -> Self`;
    - `pub fn filter(self, keep: impl Fn(Ability) -> bool) -> Self`;
    - `pub fn is_empty(self) -> bool`;
    - `pub fn is_subset(self, of: Self) -> bool`;
    - `pub fn iter(self) -> impl Iterator<Item = Ability>`, in `ALL` order.
  - `access` constants in `builtin.rs` (the locked roles of spec section 8, plus the owner, who is a fact rather than a role):
    - `COURSE_STUDENT = {course.learn}`;
    - `COURSE_ASSISTANT = {course.view, course.edit, roster.manage, content.edit, grades.manage, grades.view, progress.manage}`;
    - `COURSE_TEACHER = COURSE_ASSISTANT ∪ {course.publish, course.link_groups, roster.manage_staff, final_grades.manage}`;
    - `COURSE_OWNER = COURSE_TEACHER ∪ {course.delete}`;
    - `FULL_ADMIN`: every ability except `course.learn`;
    - `UNIT_BASELINE = {units.view, course.view}`: what any unit role gives, with no switch;
    - `STUDENT_ALLOWED = COURSE_ASSISTANT ∪ COURSE_STUDENT`: what a student may hold.
  - `impl CourseRole { pub const fn abilities(self) -> AbilitySet }`, in `builtin.rs`: `COURSE_TEACHER`, `COURSE_ASSISTANT` or `COURSE_STUDENT`. It is permanent, because the course roles are locked.
  - `access::stored`, with the module doc "Today's stored institution roles and unit switches read as abilities; PR 1b replaces this with the role catalog". It has:
    - `pub fn institution(role: Role) -> (Kind, AbilitySet)`: `Admin` is `(Staff, FULL_ADMIN)`, `Teacher` is `(Staff, {courses.create})`, `Student` is `(Student, EMPTY)`;
    - `pub fn role_of(kind: Kind, abilities: AbilitySet) -> Role`: `Admin` when `abilities` has `RolesDefine`, otherwise `Teacher` for `Staff` and `Student` for `Student`;
    - `impl UnitAbility { pub const fn abilities(self) -> AbilitySet }`:

      | switch | abilities |
      |---|---|
      | `view_grades` | `grades.view` |
      | `edit_content` | `content.edit`, `progress.manage` |
      | `grade` | `grades.manage`, `final_grades.manage` |
      | `manage_roster` | `roster.manage`, `roster.manage_staff`, `course.link_groups` |
      | `manage_courses` | `course.publish`, `course.edit`, `progress.manage`, `units.manage_courses` |
      | `manage_units` | `units.manage` |

- [ ] **Step 1: Write the failing tests**

`ability/tests.rs`:
- `the_names_are_the_ones_the_spec_fixes`: `Ability::ALL.map(Ability::as_str)` equals the 30 names, in order.
- `every_name_parses_back_to_its_ability`.
- `a_set_holds_what_it_was_made_of_and_nothing_else`: `of(&[GradesView, CourseLearn])` checked through `has`, `iter` order, `is_subset` and `filter`.
- `console_abilities_are_institution_abilities`: `console()` implies `level() == Institution`.

`builtin/tests.rs`:
- `full_admin_holds_everything_but_learning`.
- `only_the_course_student_role_learns`: no constant other than `COURSE_STUDENT` (and `STUDENT_ALLOWED`) has `CourseLearn`.
- `the_teacher_holds_what_the_assistant_holds_and_the_root_actions`.
- `a_student_may_hold_an_assistant_or_student_role_and_no_teacher_role`: `COURSE_ASSISTANT` and `COURSE_STUDENT` are subsets of `STUDENT_ALLOWED`; `COURSE_TEACHER` is not. No unit or institution ability is in `STUDENT_ALLOWED`.

`stored/tests.rs`:
- `every_role_comes_back_from_its_kind_and_abilities`: `role_of(institution(r)) == r` for all three roles.
- `each_switch_maps_to_the_abilities_the_spec_lists`: pin the six sets of the table.
- `every_switch_has_an_ability_no_other_switch_and_the_baseline_have`. Task 3 relies on this to read a set back as switches.

- [ ] **Step 2: Run them to see them fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access`
Expected: compile error, `Ability` not found.

- [ ] **Step 3: Implement the types, the constants and `stored`**

`AbilitySet::of` is a `const fn` with a `while` loop over the slice, so the constants are built at compile time. `FULL_ADMIN` is built from `Ability::ALL` without `CourseLearn`.

- [ ] **Step 4: Run them to see them pass, and the golden table**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access`, then `cargo test -p server --test access_golden`
Expected: PASS. The golden table is untouched: nothing reads the new items yet.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/common/src backend/crates/access/src
git commit -m "feat(access): the vocabulary of abilities, the locked role sets and the stored names (ADR-0101)"
```

---

### Task 3: `access` decides by abilities

**Files:**
- Modify: `backend/crates/access/src/actor.rs`, `extract.rs`, `test_support.rs`, `lib.rs`, `unit.rs`, `stored.rs`, `plugin.rs`
- Modify (tests): `backend/crates/access/src/tests.rs`, `backend/crates/org/src/service/tests.rs`, and `backend/crates/server/tests/access_golden.rs` (one call)
- Modify: `backend/crates/org/src/routes/units.rs:52` (`grant.abilities()` becomes `grant.switches()`)

**Interfaces:**
- Consumes: Task 2.
- Produces:
  - `Actor { user_id, kind: Kind, abilities: AbilitySet, session_id, audience }`. The field `role` and `Actor::role()` go.
    - `pub(crate) fn new(user_id: Uuid, kind: Kind, abilities: AbilitySet, session_id: Uuid, audience: Audience) -> Self`.
    - `pub(crate) fn kind(&self) -> Kind` and `pub(crate) fn abilities(&self) -> AbilitySet`.
    - `Authenticated` keeps `role: Role`. Both extractors and `Actor::for_tests` / `for_tests_in` (same signatures) build the actor through `stored::institution`.
  - `UnitGrant { pub unit_id: Uuid, pub(crate) abilities: AbilitySet }` in `unit.rs`. Its constructors move to an `impl UnitGrant` in `stored.rs` and keep their signatures:
    - `new(unit_id, switches)` is `UNIT_BASELINE` plus each switch's abilities;
    - `from_names(unit_id, names)` gives the same `Err` text for an unknown name;
    - `full(unit_id)` has all six switches.
    - `pub fn switches(self) -> Vec<UnitAbility>` lists, in `UnitAbility::ALL` order, the switches whose whole set the grant holds. It replaces `UnitGrant::abilities()`.
    - `UnitGrant::has` goes.
  - **Unchanged signatures**, rewritten on abilities: `CourseAccess` (and `is_student`), every `Action` variant, `authorize`, `course_can`, `implicit_access`, `implicit_course_owner`, `effective_unit_grant`, `course_role_allowed`, `group_role_allowed`, `unit_role_allowed`, `authorize_plugin_route`, `plugin_user`.

- [ ] **Step 1: Write the new failing tests** (in `access/src/tests.rs`)

- `a_student_gets_nothing_from_a_teacher_role_an_owner_flag_or_a_unit_grant`:
  - The actor is a student with `role: Some(Teacher)`, `is_owner: true` and `unit_grant: Some(UnitGrant::full(id))` on a published course.
  - They are `Denied` `ViewGradebook`, `EditContent`, `DeleteCourse` and `SubmitWork`.
  - The same student is `Denied` `ViewCourse` on a draft.
- `an_admin_runs_courses_in_both_sessions_and_administration_only_in_the_console`:
  - In the app, an admin is `Ok` for `EditContent` on a course they are not on, and for `ViewAllCourses`.
  - In the app they are `Denied` `ManageUsers` and `ViewUnit(None)`.
  - In the console all four are `Ok`.
- `a_writer_without_the_right_is_denied_before_the_archive_is_mentioned`: on an archived course, a student who is not on it is `Denied` `EditContent`, and an assistant on it gets `Archived`.
- `the_switches_read_back_from_every_combination`: for each of the 64 subsets `s` of `UnitAbility::ALL`, `UnitGrant::new(id, s).switches() == s`.
- `a_unit_role_with_no_switch_views_the_unit_and_its_courses_and_nothing_more`: a teacher with `UnitGrant::new(id, [])` is `Ok` for `ViewUnit` and for `ViewCourse` on a draft course, and `Denied` `EditContent`.

- [ ] **Step 2: Run them to see them fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access`
Expected: compile error on `switches`. The other new tests describe today's behaviour and must pass once it compiles.

- [ ] **Step 3: Rewrite the rules on abilities**

Delete `CourseAccess::for_actor`, `Action::for_actor`, `is_staff`, `is_owner_or_teacher`, `unit` and `has_unit_grant`. `authorize` keeps its exhaustive match (no wildcard) and its order: decide, return `Denied`, then `written_course` gives `Archived`.

Each course arm asks `course_held(actor, access, own_row)` for the action's ability, following the spec section 6 table. The specifics:
- `ManageContent` and the staff side of `ViewCourse` and `ViewContent` ask `course.view`.
- `ManageMembership` asks `roster.manage` for a `Student` target and `roster.manage_staff` for a `Teacher` or `Assistant` target, with `own_row = target_is_actor`. Every other arm passes `own_row = false`.
- The learner actions, and the learner side of `ViewCourse` and `ViewContent`, ask `course.learn` and `status.is_open_to_students()`; `ViewContent` also asks for the releases, as today.
- The actions without a course ask `institution_abilities(actor)`.
- The unit actions ask `unit_held(actor, grant)`.
- `Module` stays `roles.contains(&stored::role_of(actor.kind(), actor.abilities()))` until PR 4.
- `ViewFormer*` stay `has_rows`.

The combination, which the signatures do not determine:

```rust
/// The course role as it counts for `actor`: a student's role that holds anything a student may not is ignored whole.
fn visible_role(actor: &Actor, access: CourseAccess) -> Option<CourseRole> {
    access.role.filter(|role| actor.kind() == Kind::Staff || role.abilities().is_subset(STUDENT_ALLOWED))
}

/// What the actor holds in a course: role ∪ owner ∪ unit grant (never on their own roster row) ∪ institution.
fn course_held(actor: &Actor, access: CourseAccess, own_row: bool) -> AbilitySet {
    let staff = actor.kind() == Kind::Staff;
    let mut held = visible_role(actor, access).map_or(AbilitySet::EMPTY, CourseRole::abilities);
    if staff && access.is_owner { held = held.union(COURSE_OWNER) }
    if staff && !own_row { held = held.union(access.unit_grant.map_or(AbilitySet::EMPTY, |g| g.abilities)) }
    held.union(institution_abilities(actor))
}

/// The actor's institution abilities in this session: administration and units only in the console.
fn institution_abilities(actor: &Actor) -> AbilitySet {
    let held = match actor.kind() { Kind::Staff => actor.abilities(), Kind::Student => actor.abilities().filter(|a| STUDENT_ALLOWED.has(a)) };
    match actor.audience() {
        Audience::Console => held,
        Audience::App => held.filter(|a| !a.console() && a.level() != Level::Unit),
    }
}

/// What counts on a unit: the actor's own unit roles (never a student's), and in the console their institution abilities below the institution.
fn unit_held(actor: &Actor, held: Option<UnitGrant>) -> AbilitySet {
    let own = match actor.kind() { Kind::Staff => held.map_or(AbilitySet::EMPTY, |g| g.abilities), Kind::Student => AbilitySet::EMPTY };
    match actor.audience() {
        Audience::Console => own.union(institution_abilities(actor).filter(|a| a.level() != Level::Institution)),
        Audience::App => own,
    }
}
```

The other public rules, each to match the golden table:
- `effective_unit_grant(actor, unit_id, held)` is `Some(UnitGrant { unit_id, abilities: unit_held(actor, held) })`, or `None` when that set is empty.
- `implicit_access`:
  - `Some(Via::Admin)` when `institution_abilities(actor)` holds an ability of level `Course`;
  - otherwise `Some(Via::Unit)` when the actor is staff and holds a unit grant, is not the owner, and has no visible role holding `course.view`;
  - otherwise `None`.
- `implicit_course_owner(actor)` is `actor.abilities().has(Ability::RolesDefine)`.
- `course_role_allowed(institution, course)`: with `(kind, abilities) = stored::institution(institution)`, it is false when `abilities` has `RolesDefine`; otherwise it is `kind == Staff || course.abilities().is_subset(STUDENT_ALLOWED)`.
- `group_role_allowed(r)` is `stored::institution(r).0 == Kind::Student`; `unit_role_allowed(r)` is `== Kind::Staff`.
- `authorize_plugin_route` reads the role through `stored::role_of`, and the course role through `visible_role`.
- `plugin_user` returns `stored::role_of`.

In the existing tests (`access/src/tests.rs`), make three kinds of edit. No assertion changes.
- The two helpers `actor(role)` and `app_actor(role)` call `Actor::new` directly. They build through `stored::institution(role)` instead.
- `grant.abilities()` becomes `grant.switches()`.
- `grant.has(x)` becomes `grant.switches().contains(&x)`.

- [ ] **Step 4: Run the crate's tests and the unchanged golden table**

In `access_golden.rs`, `g.abilities()` becomes `g.switches()`, and nothing else changes.

Run: `CARGO_BUILD_JOBS=2 cargo test -p access`, then `cargo test -p server --test access_golden`.
Expected: PASS. Then `git diff --exit-code backend/crates/server/tests/golden/access.txt` prints nothing.

- [ ] **Step 5: Make the workspace compile and run the crates that read these rules**

Run: `CARGO_BUILD_JOBS=2 SQLX_OFFLINE=true cargo check --workspace --all-targets --all-features`
Expected: the errors are only the rename `abilities()` to `switches()` (`org/src/routes/units.rs:52`, `org/src/service/tests.rs:734`). After it, there are none.

Run each of these separately: `cargo test -p org`, `-p teaching`, `-p events`, `-p gradebook`, `-p final-grades`, `-p plugins`. Then the server tests that cross these rules: `cargo test -p server --test` with each of `authorization`, `course_roles`, `units`, `org`, `console`, `teaching`, `groups_roster`, `plugin_routes`, `final_grades`, `architecture` and `api`.
Expected: PASS. The known failure, `content_the_core_would_refuse_is_never_proposed` in `--features ai_agent --test ai_agent`, existed before this work and is not counted.

- [ ] **Step 6: Commit**

```bash
git add backend/crates
git commit -m "refactor(access): decide by abilities; stored roles are read through access::stored (ADR-0101)"
```

---

### Task 4: Definition of done and the record

**Files:**
- Modify: `docs/decisions/planned.md` (remove the ADR-0101 line from "Accepted, not built").
- Modify: `docs/decisions/in-progress.md`: add ADR-0101 with "Built: PR 1a, `access` decides by abilities, with the locked sets and `access::stored`; behaviour unchanged, proved by the golden table. Missing: the catalog in the database (PR 1b), administration roles (PR 2), API and web (PR 3), modules and plugins (PR 4)."
- Modify: `CLAUDE.md`:
  - Section 4: in the layer list, `access     Actor and authorize` becomes `access     Actor, abilities and authorize`.
  - Section 4, the `Actor::new` and `Actor::role` line: `Actor::role` becomes `Actor::kind` and `Actor::abilities`.
  - Section 5: "No role checks anywhere except `access`" becomes "No role names anywhere except `access` (its `stored` module until PR 1b): rules ask for abilities".

- [ ] **Step 1: Run the definition of done** (CLAUDE.md section 14, the Rust part; nothing in `web/` or `desktop/` changed)

Run:
- `cargo fmt --all --check`
- `CARGO_BUILD_JOBS=2 cargo clippy --workspace --all-targets --all-features -- -D warnings`
- `CARGO_BUILD_JOBS=2 cargo clippy --workspace --all-targets --features dummy -- -D warnings`
- `SQLX_OFFLINE=true cargo check --workspace --all-targets`
- `cargo sqlx prepare --workspace --check -- --all-targets --all-features`
- `git diff --exit-code main -- backend/.sqlx backend/migrations backend/crates/api-types`

Expected: exit code 0 for each. CI runs the full `cargo test --workspace`.

- [ ] **Step 2: Update the records and commit**

```bash
git add docs/decisions CLAUDE.md
git commit -m "docs: ADR-0101 in progress, access decides by abilities"
```

---

## Next: PR 1b, the catalog in the database (its own plan, after PR 1a is reviewed)

Decisions already pinned, for that plan:

- **The migration converts rows.** Live data exists (the UCU deployment and the demo), and there are no down migrations (ADR-0055).
  - Migration `0063` converts the rows.
  - A test applies the migrations up to `0062` and inserts rows of the old shape: an admin, a teacher, a student, direct and group-linked memberships, and unit roles whose switches differ from the defaults. It then applies `0063` and asserts the new rows.
  - Check `test-support` for a helper that migrates to a given version; add one if it is missing.
- **Views are dropped and recreated, not replaced.** That covers `teaching.effective_members`, `auth.people`, `org.unit_grants` and every view that depends on them, including the 0054 read views and the 0060 progress view. A test checks that every `DECLARED_VIEWS` entry of `architecture.rs` exists after migrating.
- **The seeds are asserted:**
  - the stored locked roles equal `FULL_ADMIN`, `COURSE_TEACHER`, `COURSE_ASSISTANT` and `COURSE_STUDENT`;
  - every seeded ability name parses;
  - the converted `manager` and `viewer` sets equal `UNIT_BASELINE` plus their switches through `UnitAbility::abilities`.

  These checks matter because the catalog's "an unknown stored ability is ignored" rule would otherwise hide a misspelt core ability.
- **`roles.roles` is unique on `(level, key)`.**
- **The class of a course role (`learner`, `staff`) arrives with its column.** The about 50 SQL filters on `role = 'student'` and `IN ('teacher', 'assistant')` move to it and return the same rows. The golden table stays green.
- **`access::stored` goes.** `Actor` is built from the stored kind and roles, and `UnitGrant` from the catalog's unit-role abilities. Only `UnitAbility::abilities` and `UnitGrant::switches` stay, for the unit-roles API, until PR 2.
