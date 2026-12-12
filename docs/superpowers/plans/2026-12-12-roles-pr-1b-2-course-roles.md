# Roles PR 1b-2: the course roles on the catalog Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `teaching.memberships` points at a role of the catalog, `teaching.effective_members` carries the role's id and class instead of its name, and every query that meant "students" or "teachers" reads the class.

**Architecture:** One migration (`0065`) converts the rows and recreates the roster view from `roles.role_list`; the column `role` goes. The course roles stay the locked enum `access::CourseRole` in code (stage Б adds more), so the enum maps to the fixed ids of `roles::ids`. A reader outside `teaching` asks the roster for a class (`learner` for students, `staff` for teachers and assistants); a query that means one specific role names it by id (`ids::COURSE_ASSISTANT`) or, where the plugin API speaks names, by `roles.role_list.key`.

**Tech Stack:** Rust 2024, SQLx (`query!`, offline data in `backend/.sqlx`), Postgres 18.

**Spec:** `docs/superpowers/specs/2026-12-11-roles-design.md` (section 12, slice 1b-2; section 13 tests). Pinned decisions: the "Next" section of `docs/superpowers/plans/2026-12-12-roles-pr-1b-1-catalog-and-unit-roles.md`.

## Global Constraints

- Migrations are append-only: `0065_course_roles_on_the_catalog.sql` is new; no committed migration is edited.
- The golden table is the proof that `access` is unchanged: `git diff --exit-code f9ee5fc -- backend/crates/server/tests/golden/access.txt backend/crates/server/tests/access_golden.rs` prints nothing.
- `CourseRole`, `CourseAccess`, `Action` and the API keep their shape; the API still shows `teacher | assistant | student`.
- No role names outside `access` and `roles` in Rust; in SQL a name appears only where the plugin API speaks names.
- Rust test runs: one at a time, `CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0`. The dev database `vumlo` is never migrated: compile against a scratch database. Never `git clean -fdx`; never touch `../vumlo.toml`.
- Definition of done is CLAUDE.md section 14, plus the golden gate and the `ai_agent` baseline (27 passed, 1 failed: `content_the_core_would_refuse_is_never_proposed`).

## Review Focus

- A teacher who joined a course as a student (ADR-0004) is a `learner` there and counts as a student; the same person is `staff` in a course they teach.
- A disabled student is off the roster; a disabled teacher or assistant stays on it (the rule the view had by role name).
- A student who comes from a linked group and also has a direct membership appears once, as direct; an excluded group student does not appear.
- The assistant count counts assistants only, the student count learners only; demoting a user deletes `teacher` memberships and leaves the assistant ones.
- The database refuses a course membership that names a role of another level.

---

### Task 1: The conversion test (RED)

**Files:**
- Create: `backend/crates/server/tests/course_roles_conversion.rs`

**Interfaces:**
- Consumes: `common::bare_db_test`, `db::MIGRATOR.run_to(version, &pool)`, `test_support::insert_user`, `roles::ids`.
- Produces: the proof for 0065, written with runtime queries (the old shape is not in the schema the macros check).

- [ ] **Step 1: Write the tests.** Model the file on `roles_conversion.rs` (migrate to version 64, write rows of the old shape with runtime SQL, run the rest, read). Three tests:
  - `the_memberships_are_converted_and_the_roster_keeps_its_people`: a course with a teacher (the owner), an assistant, a direct student, a student only through a linked group, a group student with an exclusion, a group student who also holds a direct membership, and a disabled direct student. After the rest of the migrations: `teaching.memberships.role_id` is `ids::COURSE_TEACHER` / `COURSE_ASSISTANT` / `COURSE_STUDENT`; `teaching.effective_members (user_id, role_id, class, source)` equals exactly `{teacher: (COURSE_TEACHER, staff, direct), assistant: (COURSE_ASSISTANT, staff, direct), direct student: (COURSE_STUDENT, learner, direct), group student: (COURSE_STUDENT, learner, group), both: (COURSE_STUDENT, learner, direct)}`; the excluded and the disabled student are absent.
  - `a_teacher_who_holds_a_student_membership_is_a_learner_there`: an institution teacher with a direct `student` membership in a course they do not teach reads `(COURSE_STUDENT, learner, direct)`.
  - `a_course_membership_with_a_unit_role_is_refused_by_the_database`: after migrating, inserting a membership with `role_id = ids::UNIT_MANAGER` fails (foreign key on `(role_id, role_level)` with `role_level = 'course'`), and so does `role_level = 'unit'` (CHECK).
- [ ] **Step 2: Run to see RED.** `cd backend && CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0 cargo test -p server --test course_roles_conversion` with a database that has migrations up to 0064 only is not needed: the test migrates itself. Expected: the three tests FAIL (no `role_id` column / no `class` in `effective_members`), not a compile error.
- [ ] **Step 3: Commit** the test alone is not done: it is red. It is committed with Task 2.

### Task 2: Migration 0065 and every query

**Files:**
- Create: `backend/migrations/0065_course_roles_on_the_catalog.sql`
- Modify (SQL and Rust, listed by crate): `teaching` (`repo/mod.rs`, `repo/cards.rs`, `repo/admin.rs`, `Cargo.toml` gains `roles`), `final_grades/src/repo.rs`, `assessment/src/repo.rs`, `gradebook/src/repo.rs`, `gradebook/src/repo/work.rs`, `gradebook/src/repo/groups.rs`, `progress/src/repo.rs`, `content/src/repo.rs`, `flows/src/plugin_read/repo.rs`, `vumlo-cli/src/seed.rs` (+ `Cargo.toml` gains `roles`).
- Modify tests: `server/tests/migrations.rs` (the `effective_members` block and the two membership inserts), `server/tests/teaching.rs:118`, `server/tests/architecture.rs` (`VIEW_READS` gains `("teaching", "roles.role_list")`).
- Regenerate: `backend/.sqlx/`.

**Interfaces:**
- Consumes: `roles::ids::{course_role, COURSE_TEACHER, COURSE_ASSISTANT, COURSE_STUDENT}`, the view `roles.role_list (id, level, key, class)`.
- Produces: `teaching.effective_members (course_id, user_id, role_id, class, source)`, `teaching.memberships (course_id, user_id, role_id, role_level, created_at)`. Everything else keeps its Rust signature.

How each query is classified (the ledger of this slice; the `grep` over the `repo` files found no others):

| Query | Meaning | Becomes |
|---|---|---|
| every `role = 'student'` in `final_grades`, `assessment`, `gradebook`, `progress`, `content`, `teaching/repo/admin.rs:27,109`, `cards.rs:24`, `mod.rs:455` | students | `class = 'learner'` |
| `cards.rs:36`, `mod.rs:308`, `admin.rs:95` (`IN ('teacher','assistant')`) | teachers | `class = 'staff'` |
| `mod.rs:581-583` (a template's memberships, table not roster) | teachers | join `roles.role_list` on `role_id`, `class = 'staff'` |
| `cards.rs:26`, `mod.rs:457` (assistant count) | one role | `role_id = $n` bound to `ids::COURSE_ASSISTANT` |
| `mod.rs:133` (demotion deletes `teacher`) | one role | `role_id = $2` bound to `ids::COURSE_TEACHER` |
| `mod.rs:348-352` (upsert) | write | `role_id` bound to `ids::course_role(role)` |
| `mod.rs:639` roster order `CASE` | one role each | `CASE rl.key WHEN 'teacher' … 'assistant'` with the join of the next row |
| `cards.rs:22`, `mod.rs:182,299,330,385,622` (the member's own role as `CourseRole`) | the role itself | `JOIN roles.role_list rl ON rl.id = m.role_id`, `rl.key AS "role!: CourseRole"` |
| `plugin_read/repo.rs:313-317,407` (the plugin API speaks names) | one role by name | join `roles.role_list`, `rl.key` |
| `seed.rs:200,208` | write | `role_id` bound to `ids::COURSE_TEACHER` / `COURSE_STUDENT` |
| `mod.rs:661` (`'student'` for a former member), `mod.rs:713-715` (`auth.people.role`, institution role, 1b-3) | not a course role in the table | unchanged |

- [ ] **Step 1: Migration `0065_course_roles_on_the_catalog.sql`.** Same shape as 0064: `DROP VIEW teaching.effective_members`; `memberships` gains `role_id uuid` and `role_level text NOT NULL DEFAULT 'course' CHECK (role_level = 'course')`; fill `role_id` from `role` through the three fixed ids; `SET NOT NULL`, composite foreign key `memberships_role_fkey (role_id, role_level) REFERENCES roles.roles (id, level)`, `DROP COLUMN role`. Recreate the view `teaching.effective_members (course_id, user_id, role_id, class, source)`: direct rows join `roles.role_list` for the class and keep the old rule (`class <> 'learner' OR u.status = 'active'`); the group rows give the student role of the catalog (the class read from `roles.role_list` for that id) with the old conditions unchanged (active, institution role `student`, no direct membership, no exclusion). Comment it like 0064.
- [ ] **Step 2: Scratch database.** `docker compose up -d --wait postgres` (from the repo root); create a scratch database; `sqlx migrate run --source backend/migrations` and the two module SQL files (`crates/modules/{dummy,ai_agent}/migrations`) against it. Not the dev database `vumlo`.
- [ ] **Step 3: Teaching.** `teaching/Cargo.toml` gains `roles.workspace = true`. Change the queries of `repo/mod.rs`, `repo/cards.rs` and `repo/admin.rs` as the table says; `upsert_membership` and `delete_teacher_memberships` bind the ids. The Rust types (`CourseRole`, `RosterEntry`, `Membership`, `Person`, `CourseRow`) do not change.
- [ ] **Step 4: The other crates.** `role = 'student'` to `class = 'learner'` in `final_grades`, `assessment`, `gradebook` (three files), `progress`, `content`; `plugin_read/repo.rs` as the table says; `vumlo-cli` seed and its `Cargo.toml`.
- [ ] **Step 5: Tests of the old shape.** `migrations.rs` reads `role` from `effective_members` and writes memberships with names at the migration-12 and migration-1578/1594 blocks: those tests migrate fully, so they now write `role_id` and read `class`/`role_id`; keep every assertion's meaning (without links the roster is exactly the memberships; a role change shows; a delete shows). `teaching.rs:118` reads the role of a membership: read the `key` through `roles.role_list`. `architecture.rs`: `VIEW_READS` gains `("teaching", "roles.role_list")`.
- [ ] **Step 6: Compile and prepare.** `DATABASE_URL=<scratch> CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0 cargo check --workspace --all-targets` with `SQLX_OFFLINE` unset, then `cargo sqlx prepare --workspace -- --all-targets --all-features`. Expected: no error; `.sqlx` changes.
- [ ] **Step 7: GREEN.** One at a time, each ends `ok`: `-p roles`, `-p teaching`, `-p org`, `-p access`; `-p server --test course_roles_conversion --test roles_conversion --test access_golden --test architecture --test migrations --test read_views --test courses --test course_roles --test teaching --test groups_roster --test gradebook --test final_grades --test progress --test assessment --test content` (names as `ls backend/crates/server/tests` shows; every test file that reaches a roster query); `--features ai_agent --test ai_agent` equals the baseline. Golden gate prints nothing.
- [ ] **Step 8: Commit.** `git add` the migration, the code, the tests, `.sqlx`; message `refactor(teaching): course roles live in the role catalog; the roster carries role id and class (ADR-0101)`.

### Task 3: Definition of done and the record

**Files:**
- Modify: `CLAUDE.md` (section 4 declared views gain `roles.role_abilities_of` and `roles.role_list`; section 5 says `stored` goes in PR 1b-3), `ARCHITECTURE.md` (the roster view and the `memberships` column), `docs/decisions/in-progress.md` (ADR-0101 line: built through 1b-2), `docs/superpowers/plans/2026-12-12-roles-pr-1b-1-catalog-and-unit-roles.md` is left as it is.

- [ ] **Step 1: Docs** as listed; `grep -n "memberships\|effective_members" ARCHITECTURE.md` shows what to correct.
- [ ] **Step 2: CLAUDE.md section 14**, each exit 0: `cargo fmt --all --check`; `cargo clippy --workspace --all-targets -- -D warnings` (plain, `--all-features`, `--features dummy`); `SQLX_OFFLINE=true cargo check --workspace --all-targets` (plain, `--features dummy`); `cargo sqlx prepare --workspace --check -- --all-targets --all-features`; `cargo test --workspace`; `cargo test --workspace -- --test-threads=16`; `cargo test --workspace --features dummy`; golden gate.
- [ ] **Step 3: Commit** `docs: course roles are on the catalog; ADR-0101 slice 1b-2 built`.

## Next: slice 1b-3 (its own plan)

As pinned in the 1b-1 plan: institution roles (`0066`), `kind`, `auth.user_roles`, the `Actor` from the catalog, `access::stored` deleted.
