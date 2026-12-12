# Roles PR 1b-3: the institution roles on the catalog Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person has a `kind` and holds institution roles from the catalog (`auth.user_roles`); the `Actor` is built from them; `access::stored` is deleted; `auth.users.role` is gone.

**Architecture:** Migration `0066` adds `auth.users.kind` and `auth.user_roles`, converts `role` (`admin` to `full_admin`, `teacher` to the institution `teacher`, `student` to none), recreates `auth.people` and `teaching.effective_members` without `role`, and drops the column. `auth` reads a person's institution abilities from the catalog (a view of its own, `auth.accounts`) and hands `kind` and an `AbilitySet` to `access`. `common::Role` stays as the value the API shows until PR 3, and is **derived**: `access::role_of(kind, abilities)`. The API still reads and writes a `role`; `auth` maps it to a kind and role ids (`roles::ids::of_role`).

**Tech Stack:** Rust 2024, SQLx (offline data in `backend/.sqlx`), Postgres 18.

**Spec:** `docs/superpowers/specs/2026-12-11-roles-design.md` (sections 5, 7, 12, 13). Pinned decisions: the "Next" section of `docs/superpowers/plans/2026-12-12-roles-pr-1b-1-catalog-and-unit-roles.md`.

## Global Constraints

- Migrations are append-only: `0066_institution_roles_on_the_catalog.sql` is new.
- The golden table gate prints nothing: `git diff --exit-code f9ee5fc -- backend/crates/server/tests/golden/access.txt backend/crates/server/tests/access_golden.rs`. The golden test calls `course_role_allowed(Role, ..)`, `group_role_allowed(Role)` and `unit_role_allowed(Role)` and builds actors with `Actor::for_tests(.., Role, ..)`: those signatures stay, and they hold no `stored` call.
- The API keeps `role` (`User.role`, `UpdateUserRequest.role`, `/me`): its value is `access::role_of(kind, abilities)`; PR 3 replaces it.
- A role name in Rust lives only in `access` and `roles`; SQL asks the catalog by id (`roles::ids`) or an ability by the name the enum gives (`Ability::as_str`, bound as a parameter).
- One `Role` to catalog mapping, `roles::ids::of_role(Role) -> (Kind, Option<Uuid>)`: `admin` is `(staff, full_admin)`, `teacher` is `(staff, institution teacher)`, `student` is `(student, none)`. It is the inverse of `role_of` and goes with `Role` in PR 3.
- Rust test runs: one at a time, `CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0`. The dev database `vumlo` is never migrated: compile against a scratch database. Never `git clean -fdx`; never touch `../vumlo.toml`.
- Definition of done: CLAUDE.md section 14, the golden gate, the `ai_agent` baseline (27 passed, 1 failed: `content_the_core_would_refuse_is_never_proposed`).

## Review Focus

- The last active full administrator cannot be demoted, disabled or have `full_admin` taken away (`lock_active_admins` reads the catalog now); two of them race without losing both.
- A student-kind person never holds an institution role over the kind cap: an assignment is refused by `auth`, and an over-cap ability in the catalog is masked by the resolver.
- A person who changes role in the API (`admin` to `teacher` to `student`) ends with the right kind and exactly the right assignment, not an old one beside it.
- The console session is still for administrators only (the holder of `roles.define`); a demoted administrator's console sessions stop working on the next request.
- Google's first sign-in still creates a student (kind `student`, no role); the CLI's `create admin` and the demo seed still write people the app can sign in.
- An unknown ability name in the catalog on an institution role is ignored, not an error.

---

### Task 1: The proofs, written first (RED)

**Files:**
- Create: `backend/crates/server/tests/institution_roles_conversion.rs`
- Modify: `backend/crates/access/src/ability/tests.rs` (or the file `ability.rs` declares), new `backend/crates/access/src/role/tests.rs` is Task 2's.

**Interfaces:**
- Consumes: `common::bare_db_test`, `db::MIGRATOR.run_to(version, &pool)`, `test_support::insert_user` (still writes the old shape until Task 3: use it at version 65), `roles::ids`.
- Produces: the proof for 0066 over rows of the old shape (runtime queries), and the failing test for `AbilitySet::from_names`.

- [ ] **Step 1: Conversion tests.** Model the file on `course_roles_conversion.rs` (migrate to 65, write, run the rest, read):
  - `the_institution_roles_are_converted`: an admin, two teachers (one disabled) and two students; after the rest: `auth.users.kind` is `staff` for admin and teachers, `student` for students; `auth.user_roles (user_id, role_id, role_level)` is exactly `{admin: (FULL_ADMIN, institution), each teacher: (INSTITUTION_TEACHER, institution)}`; the column `auth.users.role` is gone.
  - `the_people_view_carries_kind_and_abilities`: after migrating, `auth.people` has `kind` and `abilities` (text array, sorted as `array_agg(DISTINCT ..)` gives) and no `role`; the admin's abilities equal the names of `access::FULL_ADMIN`, a teacher's are `{courses.create}`, a student's `{}`.
  - `the_roster_still_brings_group_students_and_only_active_ones`: a linked group with an active student and a disabled student, an institution teacher in the group; after migrating `teaching.effective_members` holds the active student (source `group`) and not the others (the view is recreated in 0066 on `kind`).
  - `a_user_row_cannot_hold_a_unit_role_as_an_institution_role`: inserting into `auth.user_roles` with `role_id = ids::UNIT_MANAGER` fails with code `23503` (and a `role_level` of `unit` with `23514`).
- [ ] **Step 2: `AbilitySet::from_names`.** In `access`: a test that `AbilitySet::from_names(&["courses.create".to_owned(), "no.such".to_owned()])` equals `AbilitySet::of(&[Ability::CoursesCreate])` (a name nobody registered is ignored) and that an empty slice is `AbilitySet::EMPTY`.
- [ ] **Step 3: Run to see RED.** `cargo test -p server --test institution_roles_conversion` and `cargo test -p access from_names`. Expected: the conversion tests FAIL on the missing `kind` column / table, and the access test does not compile or fails; not an unrelated error.
- [ ] **Step 4:** committed with Task 3 (red until then).

### Task 2: `access` without `stored`

**Files:**
- Modify: `access/src/lib.rs`, `extract.rs`, `unit.rs`, `plugin.rs`, `test_support.rs`, `ability.rs`; delete `stored.rs` and `stored/tests.rs`; create `access/src/role.rs` (+ `role/tests.rs`).

**Interfaces:**
- Consumes: `common::{Kind, Role}`, `AbilitySet`, `FULL_ADMIN`, `Ability::{RolesDefine, CoursesCreate}`.
- Produces:
  - `AbilitySet::from_names(names: &[String]) -> AbilitySet`: unknown names ignored (and `UnitGrant::from_abilities` uses it).
  - `pub fn role_of(kind: Kind, abilities: AbilitySet) -> Role` in `role.rs` (the body of today's `stored::role_of`; its tests move with it), exported from the crate root.
  - `Authenticated { user_id, kind: Kind, abilities: AbilitySet, session_id, audience, must_change_password }` (replaces `role: Role`); `actor_of` builds `Actor::new(.., kind, abilities, ..)`.
  - `course_role_allowed(Role, CourseRole)`, `group_role_allowed(Role)`, `unit_role_allowed(Role)` keep their signatures and say what they said by role: admins hold no course role, only students are in groups, only staff hold a unit role; the three rules read the course role's abilities against `STUDENT_ALLOWED` as before.
  - `test_support.rs` holds a private `institution_of(Role) -> (Kind, AbilitySet)` (the table `stored::institution` had) for `Actor::for_tests(_in)`.

- [ ] **Step 1: Implement** the above; `from_names` first (Task 1's test goes GREEN). `plugin.rs` and `lib.rs:514` call `role_of`.
- [ ] **Step 2: Verify.** `cargo test -p access` (all green, the moved tests included); `cargo check -p access`. Dependents do not compile until Task 3 (`Authenticated`): that is expected; commit with Task 3.

### Task 3: Migration 0066, `auth`, and every reader and writer

**Files:**
- Create: `backend/migrations/0066_institution_roles_on_the_catalog.sql`
- Modify: `roles/src/ids.rs` (+`roles/Cargo.toml` gains `common`), `auth` (`model.rs`, `model/account.rs`, `repo.rs`, `service.rs`, `service/*`, `routes/mod.rs`, `state.rs`, `Cargo.toml` gains `roles`), `org` (`repo.rs` unit candidates, `service.rs`), `learning/teaching` (`repo/mod.rs` candidates, `service/mod.rs`), `learning/flows` (`people/service.rs`), `modules/ai_agent` (`tools/admin.rs`), `vumlo-cli` (`admin.rs`, `seed.rs`), `server/src/main.rs`, `test-support/src/lib.rs`, `server/tests/architecture.rs`.
- Modify tests that write or read the old column (listed by `grep -rn "auth.users" crates --include=*.rs | grep -i role` over `tests/`, `tests.rs`): `console.rs`, `identity_audit.rs`, `facts.rs`, `final_grades.rs`, `migrations.rs`, `registration.rs`, `identity.rs`, `course_roles.rs`, `auth/src/service/tests.rs`, `vumlo-cli/tests/commands.rs`.
- Regenerate: `backend/.sqlx/`.

**Interfaces:**
- Consumes: Task 2's `Authenticated`, `role_of`, `AbilitySet::from_names`.
- Produces: `roles::ids::of_role(Role) -> (Kind, Option<Uuid>)`; `auth::User { kind: Kind, abilities: AbilitySet, .. }` with `fn role(&self) -> Role` (derived); `auth.people (id, name, surname, email, kind, status, email_verified, abilities)`; `NewUser.role` and `UserUpdate.role` keep their `Role` type (the API's value).

Classification of what reads or writes the old column (the ledger of this slice):

| Where | Meaning | Becomes |
|---|---|---|
| `auth::repo` reads of a user (about 14) | the person | read `auth.accounts` (`kind`, `abilities`); `User::role()` derives the API value |
| `auth::repo` create / update of a user (`role`) | write | `kind` on `auth.users`, then `auth.user_roles` replaced for that person (`roles::ids::of_role`), in the one transaction; refuse over the kind cap |
| `role_counts` | people by role | `kind` and whether `roles.define` is among `abilities` (`student`: kind student; `admin`: holds it; `teacher`: the rest of staff) |
| list filter `role = $1` | filter by API role | `(kind, admin?)` parameters from `of_role` and `abilities` |
| `lock_active_admins` | the last full administrator | active people who hold `ids::FULL_ADMIN` in `auth.user_roles`, `FOR UPDATE` |
| `find_session` (`s.audience = 'app' OR u.role = 'admin'`) | console is for administrators | `OR $name = ANY(abilities)` bound to `Ability::RolesDefine.as_str()`; the row also gives `kind` and `abilities` for the `Actor` |
| org unit candidates (`role IN ('teacher','admin')`) | staff | `kind = 'staff'` on `auth.people` |
| teaching `search_candidates` (`role <> 'admin'`) | not an administrator | `NOT ($name = ANY(u.abilities))`, `Ability::RolesDefine.as_str()` bound; the role shown is `role_of(kind, abilities)` |
| `vumlo-cli` `create admin`, seed; `server/main.rs`; `test-support::insert_user` | write | `kind` plus an `auth.user_roles` row by `of_role` |

- [ ] **Step 1: Migration `0066`.** In one transaction, in this order: `auth.users` gains `kind` (`CHECK (kind IN ('student','staff'))`), filled from `role` (`student` to `student`, else `staff`), `NOT NULL`; `auth.user_roles (user_id REFERENCES auth.users, role_id, role_level DEFAULT 'institution' CHECK, PRIMARY KEY (user_id, role_id), FOREIGN KEY (role_id, role_level) REFERENCES roles.roles (id, level))` filled (`admin` to `…0101`, `teacher` to `…0102`); `DROP VIEW teaching.effective_members, auth.people`; `DROP COLUMN role`; create `auth.accounts` (every column of `auth.users`, plus `abilities text[]` as the sorted distinct abilities of the person's institution roles, `'{}'` when none, read through `roles.role_abilities_of`); recreate `auth.people (id, name, surname, email, kind, status, email_verified, abilities)` from `auth.accounts`; recreate `teaching.effective_members` as in 0065 with `u.kind = 'student'` in the group branch. Comment it like 0065.
- [ ] **Step 2: Scratch database** as in 1b-2 (`sqlx migrate run`, the module SQL files into schemas `mod_dummy` and `mod_ai_agent`); not the dev database.
- [ ] **Step 3: `roles` and `auth`.** `roles::ids::of_role`; `auth` model, repo, service, routes as the table says; the kind-cap check is one function used by every assignment (it reads the role's abilities through `roles::abilities_of` and refuses a `student` kind whose abilities are not within `STUDENT_ALLOWED`); the API role mapping functions (`api_role`, `domain_role`) stay. `Authenticated` carries `kind` and `abilities` from `find_session`.
- [ ] **Step 4: The other crates and tests of the old shape** as the table and the file list say. `architecture.rs`: `VIEW_READS` gains `("auth", "roles.role_abilities_of")`.
- [ ] **Step 5: Compile and prepare** against the scratch database, then `cargo sqlx prepare --workspace -- --all-targets --all-features`.
- [ ] **Step 6: GREEN.** `cargo test --workspace --no-fail-fast`: Task 1's tests pass; every other target is as before (1801 plus the new ones); `ai_agent` baseline; golden gate clean.
- [ ] **Step 7: Commit** `refactor(auth): institution roles live in the role catalog; access::stored is gone (ADR-0101)`.

### Task 4: Definition of done and the record

**Files:** `CLAUDE.md` (section 4 layer note for `auth`; section 5: "No role names anywhere except `access` and `roles`"), `ARCHITECTURE.md` (the `auth` schema, `auth.people`, the actor), `docs/decisions/in-progress.md` (ADR-0101 built through 1b-3), `docs/superpowers/specs/2026-12-11-roles-design.md` only if the build contradicts it.

- [ ] **Step 1: Docs.** `grep -n "users.role\|role:" ARCHITECTURE.md` shows what to correct.
- [ ] **Step 2: CLAUDE.md section 14**, each exit 0: fmt; clippy (plain, `--all-features`, `--features dummy`); `SQLX_OFFLINE=true cargo check --workspace --all-targets` (plain, dummy); `cargo sqlx prepare --workspace --check -- --all-targets --all-features`; `cargo test --workspace`; `-- --test-threads=16`; `--features dummy`; `ai_agent`; the golden gate.
- [ ] **Step 3: Commit** `docs: institution roles are on the catalog; ADR-0101 slice 1b-3 built`.

## Next

PR 2 (administration roles: `support`, `enrolment_office`, `plugins_admin`; several roles per person; the console gate by ability; rules 4 to 8; custom unit roles widen `UNIT_CARRIED` on purpose), then PR 3 (API and web without role names; `Role`, `role_of` and `of_role` go) and PR 4 (modules and plugins).
