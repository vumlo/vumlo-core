# Roles PR 2a-1: the institution roles leave the API and the screens: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** People are described in the API, the web app and the console by `kind`, the ids of the institution roles they hold, and what they may do (`can`, `console`); `common::Role` is deleted; nobody may do anything they could not do before.

**Architecture:** `access` keeps the only role-name type, renamed `ContractRole`, for the plugin contract `api = "2"` and the module permissions (PR 4 replaces both). `auth` describes a person by `kind` and role ids, and checks the console, the last full administrator and CLI recovery by ability or by the `full_admin` id. The catalog gets a read endpoint (`GET /roles`). The web app and the console decide by `kind`, `can` and `console`, and label roles from the catalog.

**Tech Stack:** Rust (Axum, SQLx, Postgres 18, utoipa, garde), Next.js and Vite (TypeScript), openapi-typescript, MSW mocks.

**Spec:** `docs/superpowers/specs/2026-12-12-roles-pr-2-administration-design.md` (slice 2a), built on `docs/superpowers/specs/2026-12-11-roles-design.md`.

**Base:** branch `feat/roles-2-administration` (on #97, `feat/roles-1b-institution`). The PR's base is `feat/roles-1b-institution`.

## Scope ruling

Slice 2a of the design ("no role name in the API and the screens") is split, as PR 1b was, into three whole PRs:
**2a-1** the institution roles (this plan), **2a-2** the course roles (`CourseRole`, `CardRole` in the DTOs; a membership
written by role id; the web's course checks onto `course_can` and `class`), **2a-3** the unit roles (`UnitRole` in the
DTOs; `/admin/unit-roles/{role}` by role id). Each leaves the product working and is reviewed on its own.

## Global Constraints

- Behaviour is unchanged: who may do what is exactly as before. Proof: `git diff --exit-code f9ee5fc -- backend/crates/server/tests/golden/access.txt` prints nothing (the golden test's *inputs* in `access_golden.rs` change, its answers do not).
- No role name in Rust outside `access` and `roles`, and none in `web/src` or `web-admin/src` (role *keys* from the catalog are labels, never compared).
- The plugin contract `api = "2"` and the module manifest keep their role names (`ContractRole`); nothing else uses that type.
- Migrations are append-only; the new one is `0067`. Live data exists: it converts what is stored.
- CLAUDE.md section 14 in full, including `web/` and `web-admin/` `typecheck` and `build` after `vumlo-cli brand apply`; `desktop/` has no role use and is not touched. `ai_agent` baseline: 27 passed, 1 failed (`content_the_core_would_refuse_is_never_proposed`).
- Files are changed with the editor tools, not scripts. Cargo with `CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0`, one long run at a time. `cargo sqlx prepare` against a scratch database, never the dev database `vumlo`.

## Review Focus

1. A `PATCH` that makes a staff member a `student` but leaves their staff roles (no `roles` in the body): refused `409`, nothing written; with `roles: []` it succeeds.
2. `roles` naming a course or unit role, or an id that is no role: `422`, nothing written.
3. The last active full administrator: `roles` without `full_admin`, `kind: "student"`, or `status: "disabled"` on them is `409`.
4. A full administrator's **app** session: `/me` answers `console: true` and a `can` without any console ability; their **console** session answers `can` with the console abilities.
5. Audit rows written before `0067` (`user.create` with `role`, `user.role_change` with `from`/`to` names) are converted and render like new ones.

---

### Task 1: `access` without `common::Role`

**Files:**
- Modify: `backend/crates/access/src/role.rs` (+ `role/tests.rs`), `lib.rs`, `plugin.rs`, `unit.rs`, `test_support.rs`, `tests.rs`, `extract.rs` if it names `Role`.
- Modify: `backend/crates/common/src/lib.rs`, delete `backend/crates/common/src/role.rs`.
- Modify: `backend/crates/server/tests/access_golden.rs` (inputs only), every `Actor::for_tests(_in)` call (61 calls in 20 files).

**Interfaces:**
- Produces:
  - `access::ContractRole { Admin, Teacher, Student }` (`text_enum!`, `"admin" | "teacher" | "student"`), doc: the role names of the plugin contract `api = "2"` and of module permissions, replaced by abilities in ADR-0101 PR 4.
  - `access::contract_role(kind: Kind, abilities: AbilitySet) -> ContractRole` (today's `role_of`, renamed).
  - `access::opens_console(kind: Kind, abilities: AbilitySet) -> bool`: holds at least one console ability after the kind cap.
  - `access::institution_can(actor: &Actor) -> AbilitySet`: the institution abilities that count in the actor's session (today's private `institution_abilities`).
  - `Ability::console_names() -> Vec<&'static str>`: the names of the console abilities, for SQL.
  - `course_role_allowed(kind: Kind, abilities: AbilitySet, course: CourseRole) -> bool` (false for a holder of `roles.define`, as today); `group_role_allowed(kind: Kind) -> bool`; `unit_role_allowed(kind: Kind) -> bool`.
  - `access::test_support::Profile { FullAdmin, Teacher, Student }` (feature `testing`); `Actor::for_tests(user_id, Profile, session_id)`, `Actor::for_tests_in(user_id, Profile, session_id, Audience)`.
  - `PluginUser.role`, `PluginRoute.roles`, `module_api::Permission.roles` are `ContractRole`.

- [ ] **Step 1: Write the failing tests** in `access/src/role/tests.rs`:
  - `the_console_opens_for_any_console_ability_and_never_for_a_student`: `opens_console(Staff, FULL_ADMIN)`; `opens_console(Staff, AbilitySet::of(&[Ability::MailView]))`; not `opens_console(Staff, AbilitySet::of(&[Ability::CoursesCreate]))`; not `opens_console(Student, FULL_ADMIN)`; not `opens_console(Staff, EMPTY)`.
  - `a_contract_role_is_what_role_of_was`: the three cases `role_of` had, by `contract_role`.
  - In `access/src/tests.rs`, `what_counts_in_a_session`: `institution_can` of a full administrator's app actor has no console ability and has `CoursesViewAll`; in a console session it equals `FULL_ADMIN`; a student's is empty.
- [ ] **Step 2: Run** `cargo test -p access`. Expected: does not compile (`opens_console`, `contract_role`, `institution_can`, `Profile` missing).
- [ ] **Step 3: Implement** the Interfaces above. Move `Role` out of `common` into `access/src/role.rs` as `ContractRole`; delete `common/src/role.rs` and its re-export. Rewrite every `Actor::for_tests(.., Role::X, ..)` to `Profile::X` (`Admin` → `FullAdmin`). In `access_golden.rs`, build each profile from `Profile` and call the predicates with the profile's kind and abilities; keep every label it prints.
- [ ] **Step 4: Run** `cargo test -p access` (pass). The rest of the workspace, the golden test included, compiles only after Task 3; the golden test and its gate run in Task 3 Step 4.
- [ ] **Step 5:** no commit yet; Tasks 1 to 3 are one commit (the workspace compiles only after Task 3).

### Task 2: Migration `0067` and `auth` by kind and role ids

**Files:**
- Create: `backend/migrations/0067_people_by_kind_and_role_ids.sql`
- Modify: `backend/crates/auth/src/{model.rs, model/account.rs, repo.rs, service.rs, routes/mod.rs, routes/me.rs, routes/admin.rs}`, `auth/src/service/tests.rs`
- Test: `backend/crates/server/tests/institution_roles_api.rs` (new), `backend/crates/server/tests/migrations.rs`

**Interfaces:**
- Consumes: Task 1's `opens_console`, `within_kind_cap`, `Ability::console_names`.
- Produces:
  - `auth::User { id, email, name, surname, kind: Kind, roles: Vec<Uuid>, abilities: AbilitySet, status, must_change_password, created_at }` (no `role()`; `roles` sorted).
  - `NewUser { email, name, surname, kind: Kind, roles: Vec<Uuid> }`; `UserUpdate { name, surname, kind: Option<Kind>, roles: Option<Vec<Uuid>>, status }`.
  - `AuthError::UnknownRole` (a role id that is not an institution role) → `422` with `errors: [{field: "roles"}]`; `RoleOverKindCap` → `409`, checked on the person's resulting kind and roles.
  - `UserFilter { kind: Option<Kind>, role_id: Option<Uuid>, status, email, .. }`.
  - `role_counts` → `PeopleCounts { all, student, staff, disabled, by_role: Vec<(Uuid, i64)> }`.

- [ ] **Step 1: Write the failing tests** in `server/tests/institution_roles_api.rs` (against the real server, `common::` helpers):
  - `a_person_is_described_by_kind_and_role_ids`: `/me` of a seeded admin has `kind: "staff"`, `roles: [full_admin id]`, no `role` key; a student has `kind: "student"`, `roles: []`.
  - `me_says_what_counts_in_this_session`: admin app session: `console == true`, `can` contains `"courses.view_all"` and no console ability name; admin console session: `can` contains `"people.manage"`; teacher: `can == ["courses.create"]`, `console == false`.
  - `kind_and_roles_are_changed_together` (Review Focus 1): `PATCH {kind: "student"}` on a teacher is `409`; `PATCH {kind: "student", roles: []}` is `200` and the person is a student with no roles.
  - `only_institution_roles_are_given` (Review Focus 2): `roles` with `COURSE_STUDENT`, with `UNIT_MANAGER`, with a random id: each `422`, and the person is unchanged.
  - `the_last_full_administrator_stays` (Review Focus 3): on the only admin, `roles: [teacher id]`, `kind: "student", roles: []`, `status: "disabled"`: each `409`.
  - `people_are_listed_by_kind_and_role`: `?kind=staff` and `?role_id=<teacher id>` filter as their names say.
  - In `migrations.rs`, `old_audit_rows_name_kind_and_role_ids` (Review Focus 5): migrate to 66, write a `user.create` row with `{"role": "teacher"}` and a `user.role_change` row with `{"from": "teacher", "to": "admin"}`, migrate to 67, read them back as `{"kind": "staff", "roles": [teacher id]}` and `{"from": {"kind": "staff", "roles": [teacher id]}, "to": {"kind": "staff", "roles": [full_admin id]}}`.
- [ ] **Step 2: Run** them. Expected: FAIL (the old shape: `role` present, `kind` absent; the migration test fails on the old meta).
- [ ] **Step 3: Migration `0067`.** Recreate `auth.accounts` with an explicit column list (no `u.*`, which froze the list in 0066) plus `abilities` and `role_ids uuid[]` (sorted, `'{}'` when none); recreate `auth.people` on it (unchanged columns). Convert `events.audit_log` meta of `user.create` (`role` → `kind` and `roles`) and `user.role_change` (`from`/`to` names → `{kind, roles}`) by the mapping of 0066 (`admin` → staff and `full_admin`, `teacher` → staff and `institution_teacher`, `student` → student and none).
- [ ] **Step 4: `auth`.** Reads take `role_ids` into `User.roles`. Create and update write `kind` and replace `auth.user_roles` with the given ids (a foreign-key or level failure is `UnknownRole`); the kind cap is checked on the result (`kind` given or kept, `roles` given or kept). The last-admin guard: the person holds `roles::ids::FULL_ADMIN` and is active before, and after the update does not, or is disabled. The console: `complete_login` uses `opens_console(user.kind, user.abilities)`; `find_session` gates a console session with `u.abilities && $n::text[]` bound to `Ability::console_names()`. CLI recovery (`admin_for_cli`, `set_admin_password_from_cli`): active and `roles` contains `FULL_ADMIN`. Registration and Google's first sign-in: `kind: Student, roles: []`. Audit meta: `user.create {kind, roles}`; a change of kind or roles writes one `user.role_change {from: {kind, roles}, to: {kind, roles}}`. `/me` answers `Me` (Task 3's DTO) from `institution_can(&actor)` and `opens_console`.
- [ ] **Step 5:** tests run in Task 3 Step 4 (the workspace compiles there).

### Task 3: The catalog endpoint, the DTOs, and every other reader and writer

**Files:**
- Modify: `backend/crates/api-types/src/{lib.rs, admin.rs, courses.rs, org.rs}`; create `api-types/src/roles.rs`.
- Modify: `backend/crates/roles/{Cargo.toml, src/lib.rs, src/ids.rs, src/repo.rs}`; create `roles/src/routes.rs`, `roles/src/state.rs`; `roles/src/tests.rs`.
- Modify: `backend/crates/server/src/{app.rs, main.rs}`, `learning/flows/src/people/{service.rs, routes.rs}`, `learning/teaching/src/{model.rs, routes/info.rs, service/mod.rs}`, `org/src/{model.rs, service.rs, routes/units.rs}`, `modules/ai_agent/src/tools/admin.rs`, `modules/ai_agent/src/lib.rs`, `modules/dummy/src/lib.rs`, `module-api/src/manifest.rs`, `plugins/src/{manifest.rs, model.rs, repo.rs}`, `vumlo-cli/src/{admin.rs, seed.rs, main.rs}`, `test-support/src/lib.rs`.
- Modify: the server tests that send or read `role` for a person (27 files; `grep -rn '"role"' crates/server/tests` lists them; a course membership's `role` stays until 2a-2).
- Regenerate: `backend/.sqlx/`, `web/openapi.json`.

**Interfaces:**
- Consumes: Tasks 1 and 2.
- Produces (API):
  - `api_types::Kind { Student, Staff }` (lowercase); `api_types::Role` deleted.
  - `User { id, email, name, surname, kind, roles: Vec<Uuid>, status, must_change_password, created_at }`.
  - `Me { #[serde(flatten)] user: User, can: Vec<String>, console: bool }`; `GET /me` answers `Me`.
  - `CreateUserRequest { email, name, surname, kind, roles: Vec<Uuid> }` (`roles` at most 16); `UpdateUserRequest { name?, surname?, kind?, roles?, status? }`; `ListUsersQuery { kind?, role_id?, status?, .. }`.
  - `UserSummary { all, student, staff, disabled, by_role: Vec<RoleCount { role_id, count }> }`; `UserFacts { kind, roles, .. }`; the course and unit `Candidate`s carry `kind` instead of `role`.
  - `GET /api/v1/roles?level=institution|unit|course` (any signed-in person; no paging; ordered by level, then key or name): `RoleList { items: Vec<CatalogRole { id, level, key: Option<String>, name: Option<String>, class: Option<String> }> }`, served by `roles::router()` from `roles::repo::list(conn, Option<Level>)`.
  - `roles::ids::of_role` deleted.
- Produces (CLI): `vumlo-cli` seed and `admin create` write `kind` and role ids; any `--role` argument becomes `--kind` plus `--role <key>` resolved through the catalog.

- [ ] **Step 1: Write the failing test** `the_catalog_lists_roles_by_level` in `server/tests/institution_roles_api.rs`: `GET /roles?level=institution` signed in as a student answers the two built-in institution roles with their fixed ids and keys `full_admin`, `teacher`; `level=course` answers three with classes; signed out is `401`.
- [ ] **Step 2: Implement** the DTOs and the endpoint; port every reader and writer in the Files list. Meanings that must survive the port: a course copy's creator may not be a `student` kind; a new owner must be staff, and is given the course `teacher` membership exactly when `course_role_allowed(kind, abilities, CourseRole::Teacher)`; a group member must be a `student` kind; the people flow's demotion side effects run when the kind goes from `staff` to `student`; the Buddy's people tools filter and show `kind` and role keys (its tool description says so); the plugin and module contracts use `ContractRole` through `contract_role`.
- [ ] **Step 3: Compile and prepare** against the scratch database: `cargo check --workspace --all-targets --all-features`, then `cargo sqlx prepare --workspace -- --all-targets --all-features`. Regenerate `web/openapi.json` from a server running on the scratch database (keys sorted with `jq -S`), then `pnpm gen:api` in `web/`.
- [ ] **Step 4: GREEN.** `SQLX_OFFLINE=true cargo test --workspace --no-fail-fast`: Task 1 to 3 tests pass, every other test passes; the golden gate prints nothing; `ai_agent` baseline holds.
- [ ] **Step 5: Commit** `refactor(api): people are described by kind, role ids and abilities; common::Role is gone (ADR-0101)`.

### Task 4: The web app and the console

**Files:**
- Modify: `web/src/lib/session.ts` (`Role` type removed; helpers below), `web/src/lib/nav.ts`, `web/src/lib/audit.ts`, `web/src/lib/api/hooks/*` (a `useRoles(level)` hook for `GET /roles`), `web/src/app/(app)/{page.tsx, courses/page.tsx, grading/page.tsx, grades/page.tsx}`, `web/src/app/(auth)/change-password/page.tsx`, `web/src/components/{shell/Shell.tsx, shell/OfflineBar.tsx, ProfileScreen.tsx, SearchScreen.tsx, CalendarScreen.tsx, courses/NewCourse.tsx, course/useCourseAccess.ts}`, `web/src/modules/ai_agent/Panel.tsx`, the i18n messages for role labels.
- Modify: `web-admin/src/components/{ConsoleShell.tsx, AdminPeople.tsx}` and the console's people editing form.
- Modify: the mocks: `web/src/mocks/{logic.ts, handlers/core.ts, handlers/admin.ts, handlers/units.ts}` and their data, `web-admin/src/mocks/{start.ts, console.ts, mail.ts}`.

**Interfaces:**
- Consumes: Task 3's generated types (`User`, `Me`, `Kind`, `CatalogRole`).
- Produces, in `web/src/lib/session.ts`: `isStudent(me)` (`kind === "student"`), `seesEveryCourse(me)` (`can` has `"courses.view_all"`), `mayCreateCourses(me)` (`can` has `"courses.create"`); everything that branched on `role` branches on one of these, `console`, or a console page's own ability.

- [ ] **Step 1:** Replace every institution-role comparison: an administrator's app home and courses list by `seesEveryCourse`; the student screens and the grades nav by `isStudent`; the grading nav for staff who do not see every course; `NewCourse` by `mayCreateCourses`; `useCourseAccess`'s `manageRoot` as `seesEveryCourse(me) || (row && (owner || !isStudent(me)))` (today's answer); the account menu's console link by `me.console`; the console's gate (`ConsoleShell`) by any console ability in `can`, and each console page shown by the ability its endpoint needs. Labels: a role's key through `role.<key>` messages, a person with no role and kind `student` as "Student".
- [ ] **Step 2:** The console's people page lists `kind` and role names, filters by kind and role, and edits `kind` and `roles` (checkboxes from `useRoles("institution")`), sending both together when the kind changes. The audit sentences read `{kind, roles}` meta through the catalog.
- [ ] **Step 3:** The mocks hold `kind` and `roles` per person and answer the new shapes (`/me` with `can` and `console`, `/roles`).
- [ ] **Step 4: Verify** from `web/` and `web-admin/` after `vumlo-cli brand apply`: `npm run typecheck`, `npm run build`, `pnpm lint` in `web/`; and `grep -rnE '\.role ?(===|!==) ?"(admin|teacher|student)"|role === "admin"' web/src web-admin/src` finds only course-membership comparisons (2a-2's).
- [ ] **Step 5: Commit** `refactor(web): the app and the console decide by kind, can and console, not by role names (ADR-0101)`.

### Task 5: Definition of done and the record

**Files:** `CLAUDE.md` (section 4: `common` holds `Kind`, not `Role`; section 5: the role names that remain are `access::ContractRole` for the plugin and module contracts until PR 4), `ARCHITECTURE.md` (the `auth` API, `/me`, `GET /roles`, the console gate by ability), `docs/decisions/in-progress.md` (ADR-0101: 2a-1 built), `web/API_GAPS.md` if an entry names `role`.

- [ ] **Step 1: Docs** as listed.
- [ ] **Step 2: CLAUDE.md section 14**, each exit 0: fmt; clippy (plain, `--all-features`, `--features dummy`); `SQLX_OFFLINE=true cargo check` (plain, dummy); `cargo sqlx prepare --workspace --check -- --all-targets --all-features`; `cargo test --workspace`; `-- --test-threads=16`; `--features dummy`; `ai_agent`; the golden gate; `web/` and `web-admin/` typecheck and build.
- [ ] **Step 3: Commit** `docs: the institution roles left the API; ADR-0101 slice 2a-1 built`.

## Next

2a-2 (course roles in the API), 2a-3 (unit roles in the API), then 2b (administration roles), 2c, 2d, PR 4.
