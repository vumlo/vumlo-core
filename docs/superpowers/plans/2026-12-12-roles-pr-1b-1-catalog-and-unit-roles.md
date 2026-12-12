# Roles PR 1b-1: The Role Catalog and the Unit Roles Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Create the role catalog (crate and schema `roles`, the built-in roles with fixed ids) and move the unit roles onto it: `org.unit_roles` points at the catalog, `org.unit_role_abilities` goes, `org.unit_grants` is read from the catalog. Live data is converted. Behaviour and API do not change.

**Architecture:** A new crate `roles` sits between `mail` and `auth` and owns the schema `roles`: the roles, their abilities (as text), two declared views, and constants with the fixed ids of the built-in roles. `org` writes a unit role's abilities only through functions of `roles`, and reads them through the declared view. Migration `0063` only adds (nothing else changes); migration `0064` converts the unit roles together with the Rust that reads them, so the tree is green after each task. A conversion test runs the migrations over rows of the old shape. The golden table of PR 1a stays green and unchanged.

**Tech Stack:** Rust 2024, Axum, SQLx (Postgres 18), `thiserror`, `uuid`.

**Spec:** `docs/superpowers/specs/2026-12-11-roles-design.md` (ADR-0101; sections 5, 7, 8, 12 and 13, PR 1b-1). Branch `feat/roles-1b-catalog`, stacked on `feat/roles-1a-abilities` (PR 1a, review open as #94).

## Global Constraints

- **The golden table does not change.** `backend/crates/server/tests/golden/access.txt` is not touched, and `git diff --exit-code f9ee5fc -- backend/crates/server/tests/golden/access.txt backend/crates/server/tests/access_golden.rs` prints nothing after every task. `Actor::for_tests` and `for_tests_in` keep their signatures.
- **No API change.** `GET` and `PUT /admin/unit-roles` and `GET /units/{id}/roles` keep speaking the six switch names (`view_grades`, `edit_content`, `grade`, `manage_roster`, `manage_courses`, `manage_units`). `server/tests/authorization.rs` is not edited.
- **Migrations are append-only (CLAUDE.md section 8).** `0063_roles_catalog.sql` and `0064_unit_roles_on_the_catalog.sql` are new files, never edited once committed. After `0064`, `backend/.sqlx/` is regenerated and committed.
- **Layers.** `roles` depends on `access`, `common` and nothing above; `org` and every layer above may depend on it. `org` writes no table of schema `roles` (CLAUDE.md section 4) and reads `roles` only through the declared view `roles.role_abilities_of`.
- **Fixed ids, one table.** Built-in roles are seeded with these ids, which are also the constants of `roles::ids`:

  | Role | Level | Id | Locked | Class |
  |---|---|---|---|---|
  | `full_admin` | institution | `019b0000-0000-7000-8000-000000000101` | yes | none |
  | `teacher` | institution | `019b0000-0000-7000-8000-000000000102` | no | none |
  | `manager` | unit | `019b0000-0000-7000-8000-000000000201` | no | none |
  | `viewer` | unit | `019b0000-0000-7000-8000-000000000202` | no | none |
  | `teacher` | course | `019b0000-0000-7000-8000-000000000301` | yes | `staff` |
  | `assistant` | course | `019b0000-0000-7000-8000-000000000302` | yes | `staff` |
  | `student` | course | `019b0000-0000-7000-8000-000000000303` | yes | `learner` |

- **What a unit role holds.** The catalog stores the abilities of `manager` and `viewer` explicitly: `UNIT_BASELINE` plus the abilities of each of its switches (`UnitAbility::abilities()`). Whoever writes them (the unit-roles API, the CLI) writes the baseline too. A reader adds nothing of its own.
- **An unregistered stored ability is ignored** when resolving (it neither errors nor grants anything), and a replace of a role's core abilities leaves such rows alone (spec section 7, section 13). The seeded names are checked to parse, so a misspelt core ability cannot hide.
- **Test conventions (CLAUDE.md section 12).** Unit tests in `foo/tests.rs` beside the file. The conversion test is a `server` integration test (the archive deletes `crates/server/tests/` whole). DB tests use `db_test`, and `bare_db_test` where the test migrates by hand.
- **How to build and run.** No new dependency outside the workspace. `CARGO_BUILD_JOBS=2`, one test target at a time. Change files with Edit and Write. Commands run from `backend/`. Database tests need `docker compose up -d --wait postgres` from the repository root and `DATABASE_URL=postgres://vumlo:vumlo@localhost:5432/vumlo`. Stop only the container you started.
- **`ai_agent` baseline.** `cargo test -p server --features ai_agent --test ai_agent` gives 27 passed and 1 failed (`content_the_core_would_refuse_is_never_proposed`) on PR 1a, before any change here. It must give exactly that after.

## Review Focus

1. **Live switches survive the conversion.** An institution that changed what `manager` may do (UCU may have) keeps exactly that set, not the defaults. Pinned by the conversion test (Task 3) with a non-default `manager` and a `viewer` with no switch.
2. **A unit role with no switch still lets its holder view the unit and its courses.** Pinned by the same test (`org.unit_grants` of the `viewer`) and by the golden table.
3. **Editing one switch does not change another.** `progress.manage` comes from both `edit_content` and `manage_courses`: setting `manager` to `{edit_content}` reads back as `{edit_content}`, not `{edit_content, manage_courses}`. Pinned in Task 3, Step 1.
4. **A unit role can never point at a role of another level.** The database refuses it (composite foreign key). Pinned in Task 3, Step 1.
5. **A stored ability nobody registered neither breaks a request nor survives a wrong way.** It is ignored when resolving and left alone by a replace. Pinned in Task 2, Step 1.
6. **Two administrators replacing the same role's abilities at once.** The replace stays under a table lock, as today (`roles::lock_abilities`), so the last one wins whole, never half of each. No test covers this today; Task 3, Step 1 adds one.
7. **An ability nobody registered used to be a decode error ("never a smaller grant"); it is now ignored.** This is a deliberate change (spec section 7 and section 13), not a regression. The two tests that pin the old rule are replaced, not deleted, in Task 3, Step 1, and the change is ledgered as a ruling.

---

### Task 1: The unit vocabulary leaves `stored` (access, no database)

**Files:**
- Modify: `backend/crates/access/src/unit.rs`, `backend/crates/access/src/stored.rs`, `backend/crates/access/src/lib.rs`
- Create: `backend/crates/access/src/unit/tests.rs`
- Modify (tests): `backend/crates/access/src/stored/tests.rs`

**Interfaces:**
- Consumes: PR 1a's `AbilitySet`, `Ability`, `UNIT_BASELINE`, `UnitAbility`, `UnitGrant`.
- Produces:
  - Everything about unit switches moves from `stored.rs` to `unit.rs` unchanged in meaning: `UnitAbility::abilities`, `UNIT_CARRIED` (`pub(crate)`), `UnitGrant::{new, full, switches}`. `stored.rs` keeps only `institution` and `role_of` until PR 1b-3. The golden table is the proof.
  - `UnitAbility::role_set(switches: impl IntoIterator<Item = UnitAbility>) -> AbilitySet`: what a unit role with these switches holds, `UNIT_BASELINE` plus the abilities of each switch. `UnitGrant::new` uses it.
  - `UnitAbility::switches_of(set: AbilitySet) -> Vec<UnitAbility>`: the switches, in `UnitAbility::ALL` order, whose whole set `set` holds. `UnitGrant::switches` uses it.
  - `UnitGrant::from_abilities(unit_id: Uuid, names: &[String]) -> UnitGrant`: the grant of stored ability names. A name that does not parse as an `Ability` is ignored. It adds nothing of its own.
  - `UnitGrant::from_names` stays until Task 3.

- [ ] **Step 1: Write the failing tests** (`unit/tests.rs`; the switch tests of `stored/tests.rs` move here and keep their assertions)
  - `a_grant_of_stored_abilities_holds_those_and_ignores_the_unregistered`: `from_abilities(id, ["units.view", "course.view", "grades.view", "mod.thing"])` holds exactly those three core abilities, and `["mod.thing"]` alone gives an empty grant.
  - `a_role_set_is_the_baseline_and_the_abilities_of_its_switches`: `role_set([])` is `UNIT_BASELINE`; `role_set([ViewGrades])` adds exactly `grades.view`; `role_set([EditContent, ManageCourses])` holds `progress.manage` once.
  - `switches_of_a_set_that_only_one_switch_made_is_that_switch`: `switches_of(role_set([EditContent]))` is `[EditContent]`, not `[EditContent, ManageCourses]`.
  - `each_switch_maps_to_the_abilities_the_spec_lists` and `every_switch_has_an_ability_no_other_switch_and_the_baseline_have`, moved from `stored/tests.rs` unchanged.

- [ ] **Step 2: Run them to see them fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access`
Expected: compile errors, `role_set`, `switches_of` and `from_abilities` not found.

- [ ] **Step 3: Move the code and add the three functions.** `UnitGrant::new(id, switches)` is `UnitGrant { unit_id, abilities: UnitAbility::role_set(switches) }`; `UnitGrant::switches` is `UnitAbility::switches_of(self.abilities)`.

- [ ] **Step 4: Run them to see them pass, and the golden table**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access`, then `cargo test -p server --test access_golden`, then `git diff --exit-code f9ee5fc -- crates/server/tests/golden/access.txt crates/server/tests/access_golden.rs`
Expected: PASS, and no diff.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/access
git commit -m "refactor(access): unit switches live with the unit vocabulary; grants can be read from stored abilities (ADR-0101)"
```

---

### Task 2: The `roles` crate and migration 0063 (additive)

**Files:**
- Create: `backend/crates/roles/Cargo.toml`, `src/lib.rs`, `src/error.rs`, `src/ids.rs`, `src/repo.rs`, `src/tests.rs`
- Create: `backend/migrations/0063_roles_catalog.sql`
- Modify: `backend/Cargo.toml` (member `crates/roles`, workspace dependency `roles = { path = "crates/roles" }`)
- Modify: `backend/crates/server/tests/architecture.rs` (see Step 3)

**Interfaces:**
- Consumes: `access::{Ability, AbilitySet, FULL_ADMIN, COURSE_TEACHER, COURSE_ASSISTANT, COURSE_STUDENT, UnitRole, CourseRole}`.
- Produces:
  - `roles::ids`: `pub const FULL_ADMIN`, `INSTITUTION_TEACHER`, `UNIT_MANAGER`, `UNIT_VIEWER`, `COURSE_TEACHER`, `COURSE_ASSISTANT`, `COURSE_STUDENT`, each a `Uuid` from the table above, and `pub fn unit_role(role: UnitRole) -> Uuid`, `pub fn unit_role_of(id: Uuid) -> Option<UnitRole>`, `pub fn course_role(role: CourseRole) -> Uuid`, `pub fn course_role_of(id: Uuid) -> Option<CourseRole>`.
  - `roles::RolesError` (`thiserror`, one variant `Db(#[from] sqlx::Error)`).
  - `pub async fn abilities_of(conn: &mut PgConnection, role_id: Uuid) -> Result<AbilitySet, RolesError>`: the core abilities the role holds; a stored name that is not an `Ability` is ignored.
  - `pub async fn replace_core_abilities(conn: &mut PgConnection, role_id: Uuid, abilities: AbilitySet) -> Result<(), RolesError>`: deletes the role's rows whose name is a core ability and inserts these; every other row stays.
  - `pub async fn lock_abilities(conn: &mut PgConnection) -> Result<(), RolesError>`: `LOCK TABLE roles.role_abilities IN SHARE ROW EXCLUSIVE MODE`.
  - Migration `0063` creates the schema `roles` and:
    - `roles.roles (id uuid PRIMARY KEY, level text NOT NULL, key text, name text, locked boolean NOT NULL, class text)` with `CHECK (level IN ('institution','unit','course'))`, `CHECK (class IN ('learner','staff'))`, `CHECK ((level = 'course') = (class IS NOT NULL))`, `CHECK (key IS NOT NULL OR name IS NOT NULL)`, `UNIQUE (level, key)`, `UNIQUE (id, level)`.
    - `roles.role_abilities (role_id uuid NOT NULL REFERENCES roles.roles (id) ON DELETE CASCADE, ability text NOT NULL, PRIMARY KEY (role_id, ability))`; no `CHECK` on the name.
    - Views `roles.role_abilities_of (role_id, level, class, ability)` and `roles.role_list (id, level, key, class)`.
    - The seven built-in roles of the table in Global Constraints, and the abilities of the five that are not unit roles, written out in SQL from `access` (`FULL_ADMIN` is every ability but `course.learn`; `teacher` at the institution is `courses.create`; the three course roles are `COURSE_TEACHER`, `COURSE_ASSISTANT` and `COURSE_STUDENT`). The unit roles get no ability here: `0064` fills them from what is stored now.

- [ ] **Step 1: Write the failing tests** (`roles/src/tests.rs`, `db_test`)
  - `the_built_in_roles_are_seeded_with_the_fixed_ids`: each constant's row in `roles.role_list` has the level, key and class of the table; `locked` matches.
  - `the_seeded_abilities_equal_the_constants_of_access`: `abilities_of` the `full_admin`, the three course roles and the institution `teacher` equals `access::FULL_ADMIN`, `COURSE_TEACHER`, `COURSE_ASSISTANT`, `COURSE_STUDENT` and `{courses.create}`.
  - `every_seeded_ability_name_parses`: every `ability` in `roles.role_abilities` parses as an `Ability` (a direct query: the crate owns the schema).
  - `an_unregistered_stored_ability_is_ignored_and_survives_a_replace`: insert `("mod.thing")` for the `viewer`; `abilities_of` ignores it; `replace_core_abilities` with `{grades.view}` leaves it in `roles.role_abilities_of` and the role holds exactly `grades.view` among core abilities.
  - `a_role_has_one_id_per_level_and_key`: inserting a second `(institution, teacher)` is refused.
  - `the_id_constants_map_back_to_their_roles`: `unit_role_of(unit_role(r)) == Some(r)` and the same for course roles, and an unknown id gives `None`.

- [ ] **Step 2: Run them to see them fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p roles`
Expected: compile error, the crate does not exist yet.

- [ ] **Step 3: Create the crate, the migration, and the architecture entries.** In `architecture.rs`:
  - add `Unit { name: "roles", dir: "roles/src", schema: Some("roles"), layer: 5 }` and raise the `layer` of every unit from `auth` up by one;
  - add `"roles.role_abilities_of"` and `"roles.role_list"` to `DECLARED_VIEWS`.

  The crate is built as the other small crates are (`mail` is the template): `lib.rs` is the public surface, `repo.rs` holds the SQL.

- [ ] **Step 4: Run them to see them pass, and everything the new layer touches**

Run: `CARGO_BUILD_JOBS=2 cargo test -p roles`, then `cargo test -p server --test architecture`, then `cargo test -p server --test access_golden`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/Cargo.toml backend/Cargo.lock backend/migrations/0063_roles_catalog.sql backend/crates/roles backend/crates/server/tests/architecture.rs
git commit -m "feat(roles): the role catalog with the built-in roles and their fixed ids (ADR-0101)"
```

---

### Task 3: The unit roles onto the catalog (migration 0064)

**Files:**
- Create: `backend/migrations/0064_unit_roles_on_the_catalog.sql`
- Create: `backend/crates/server/tests/roles_conversion.rs`
- Modify: `backend/crates/org/Cargo.toml` (`roles.workspace = true`), `backend/crates/org/src/repo.rs`, `service.rs`, `error.rs`, `lib.rs`
- Modify: `backend/crates/learning/teaching/src/service/mod.rs` (decode of `org.unit_grants`)
- Modify: `backend/crates/access/src/unit.rs` (`UnitGrant::from_names` goes), `backend/crates/access/src/tests.rs`
- Modify (tests): `backend/crates/org/src/service/tests.rs`, `backend/crates/server/tests/architecture.rs` (`VIEW_READS`)
- Regenerate: `backend/.sqlx/`

**Interfaces:**
- Consumes: Task 1 (`UnitGrant::from_abilities`, `UnitAbility::{role_set, switches_of}`) and Task 2 (`roles::*`).
- Produces (the public functions of `org` keep their signatures):
  - Migration `0064`, in this order:
    1. `DROP VIEW org.unit_grants`.
    2. `org.unit_roles` gets `role_id uuid` and `role_level text NOT NULL DEFAULT 'unit' CHECK (role_level = 'unit')`; `role_id` is filled from `role` (`manager` is `UNIT_MANAGER`, `viewer` is `UNIT_VIEWER`), set `NOT NULL`, given `FOREIGN KEY (role_id, role_level) REFERENCES roles.roles (id, level)`; the column `role` is dropped. The primary key `(unit_id, user_id)` and the cascade on the unit stay.
    3. `roles.role_abilities` gets, for `manager` and `viewer` each, the baseline (`units.view`, `course.view`) and the abilities of every switch the rows of `org.unit_role_abilities` hold for that role now (the SQL carries the table of `UnitAbility::abilities()`).
    4. `DROP TABLE org.unit_role_abilities`.
    5. `org.unit_grants (user_id, unit_id, abilities text[])` is created again: one row per person and per unit their roles cover, `abilities` the union of the abilities of the roles that cover it, read from `roles.role_abilities_of` by `role_id` (a role with no ability is an empty array).
  - `org::repo` keeps the same functions; they read and write `role_id`, and `UnitRole` is `roles::ids::unit_role_of(role_id)`. The functions of the replaced table (`list_role_abilities`, `lock_role_abilities`, `replace_role_abilities`) go. `org::role_abilities(conn)` reads each unit role's set with `roles::abilities_of` and turns it into switches with `UnitAbility::switches_of`. `org::apply_role_abilities(conn, role, abilities)` locks with `roles::lock_abilities`, then `roles::replace_core_abilities(conn, roles::ids::unit_role(role), UnitAbility::role_set(abilities))`, and returns the sorted names as now.
  - `OrgError` gains `#[from] RolesError`.
  - `org::grant_of` and `teaching`'s `unit_grant_of` return a `UnitGrant` (they cannot fail) through `UnitGrant::from_abilities`; `UnitGrant::from_names` and its test are deleted.

- [ ] **Step 1: Write the failing tests**

  `server/tests/roles_conversion.rs` (`bare_db_test`; it migrates by hand: `db::MIGRATOR.run_to(62, &pool)`, inserts rows of the old shape, then `db::MIGRATOR.run(&pool)`):
  - `the_unit_roles_are_converted_with_the_switches_they_had`: an admin and two teachers; a parent unit and a child; `org.unit_role_abilities` set to a non-default state (`manager` with all six switches, `viewer` with none); teacher A `manager` on the parent, teacher B `viewer` on the child. After the migrations: both rows hold the fixed role ids and `role_level = 'unit'`; `abilities_of` the `manager` is `UNIT_BASELINE` plus the abilities of all six switches, the `viewer`'s is `UNIT_BASELINE`; `org.unit_grants` holds A on the parent and the child, B on the child, with those names; the column `org.unit_roles.role` and the table `org.unit_role_abilities` are gone.
  - `each_switch_converts_to_the_abilities_access_gives_it`: for each of the six switches, in a fresh database, the `viewer` holds only that switch before; after the migrations its set is `UnitAbility::role_set([switch])`.
  - `a_unit_role_cannot_point_at_a_role_of_another_level`: inserting an `org.unit_roles` row whose `role_id` is the course `teacher` is refused by the database.

  `org/src/service/tests.rs`:
  - `setting_one_switch_does_not_set_the_other_that_shares_an_ability`: `manager` set to `{edit_content}` reads back as exactly `[edit_content]`, and a holder's grant allows `EditContent` and `ManageProgress` but not `PublishCourse`.
  - `a_role_set_with_no_switch_still_views`: `viewer` set to `[]`: its holder's `unit_grant` is `Some`, and `authorize(ViewUnit)` for it is allowed.

  - `two_replaces_of_one_role_do_not_interleave`: one transaction holds `lock_abilities` and has replaced `viewer` with `{grades.view}`; a second `apply_role_abilities` with `{content.edit}` is blocked (`test_support::wait_until_blocked`) until the first commits, and then `viewer` holds exactly the second set with the baseline, never a mix.

  Two tests pin the old rule that an unknown stored ability is an error, and are replaced by its opposite, `an_unregistered_ability_in_the_database_is_ignored_not_an_error`: `an_unknown_ability_in_the_database_is_an_error_not_a_smaller_grant` in `org/src/service/tests.rs` (on `grant_of`) and the same name in `learning/teaching/src/service/tests.rs` (a DB test through `load`). The new ones store `view_grades`-equivalent core abilities plus `fly`, and expect a grant of the core ones. Ledger this as a ruling: the old rule guarded a typo in a core name, which the seed test of Task 2 now guards. `a_grant_from_names_refuses_a_name_that_is_no_ability` in `access/src/tests.rs` goes with `UnitGrant::from_names`.

  The other tests of `org`, `teaching` and `access` that cover unit roles run unchanged, except where a test built a grant with `UnitGrant::from_names`: it uses `UnitGrant::new` over parsed switches.

- [ ] **Step 2: Run them to see them fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p server --test roles_conversion`, `cargo test -p org`
Expected: the conversion tests fail (no migration `0064` yet), the org tests fail on the missing migration.

- [ ] **Step 3: Write the migration, the Rust and the `architecture.rs` entry.** `VIEW_READS` gains `("org", "roles.role_abilities_of")`. Then regenerate the offline query data: `DATABASE_URL=... cargo run -p server -- migrate`, then `cargo sqlx prepare --workspace -- --all-targets --all-features`.

- [ ] **Step 4: Run them to see them pass, and every consumer, one target at a time**

Run: `cargo test -p access`, `-p roles`, `-p org`, `-p teaching`, `-p events`, `-p plugins`, `-p vumlo-cli`. Then `cargo test -p server --test` with each of `roles_conversion`, `access_golden`, `architecture`, `units`, `org`, `console`, `courses`, `teaching`, `authorization`, `api`, `cli`, `identity` and `migrations`.
Expected: PASS. Then `git diff --exit-code f9ee5fc -- backend/crates/server/tests/golden/access.txt backend/crates/server/tests/access_golden.rs` prints nothing, and the `ai_agent` run gives 27 passed and 1 failed (the baseline).

- [ ] **Step 5: Commit**

```bash
git add backend/migrations/0064_unit_roles_on_the_catalog.sql backend/crates backend/.sqlx backend/Cargo.lock
git commit -m "refactor(org): unit roles and their abilities live in the role catalog (ADR-0101)"
```

---

### Task 4: Definition of done and the record

**Files:**
- Modify: `CLAUDE.md` (section 4, the layer list: `-> roles      the role catalog: roles and their abilities, below auth (ADR-0101)` between `mail` and `auth`; the sentence on `Actor::new` is already right)
- Modify: `ARCHITECTURE.md` (the layer list and the schema list gain `roles`; line 116 and `server/tests/architecture.rs` stop naming `Actor::role`: the comment of the module, and the test `the_role_of_an_actor_is_read_only_by_access` becomes `the_kind_and_abilities_of_an_actor_are_read_only_by_access`, matching `Actor::kind` and `Actor::abilities`)
- Modify: `docs/decisions/in-progress.md` (ADR-0101: PR 1b-1 built; missing 1b-2, 1b-3, then PR 2 to 4)
- Modify: `docs/superpowers/specs/2026-12-11-roles-design.md` (section 7's migrations: "one conversion migration for each slice; the first slice also has the one that creates the catalog")

- [ ] **Step 1: Run the definition of done** (CLAUDE.md section 14, the Rust part; nothing in `web/` or `desktop/` changes)

Run, each separately and in order:
- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`, then with `--all-features`, then with `--features dummy`
- `SQLX_OFFLINE=true cargo check --workspace --all-targets`, then with `--features dummy`
- `cargo sqlx prepare --workspace --check -- --all-targets --all-features`
- `cargo test --workspace`, then `cargo test --workspace -- --test-threads=16`, then `cargo test --workspace --features dummy`
- `cargo test -p server --features ai_agent --test ai_agent` (27 passed, 1 failed, as before)
- `git diff --exit-code f9ee5fc -- backend/crates/server/tests/golden/access.txt backend/crates/server/tests/access_golden.rs`

Expected: exit code 0 for each, except the `ai_agent` run, which has exactly the one known failure.

- [ ] **Step 2: Update the records and commit**

```bash
git add CLAUDE.md ARCHITECTURE.md docs backend/crates/server/tests/architecture.rs
git commit -m "docs: the role catalog is a layer; ADR-0101 slice 1b-1 built"
```

---

## Next: slices 1b-2 and 1b-3 (their own plans, after this one is reviewed)

Decisions already pinned, so that this slice's findings can change the rest without reopening them:

**1b-2, the course roles (`0065`).**
- `teaching.memberships` gets `role_id` and `role_level = 'course'` with the composite foreign key, filled from `role` through the fixed ids (`roles::ids::course_role`); the column `role` goes. `teaching.effective_members (course_id, user_id, role_id, class, source)` is created again from `roles.role_list`; a linked group gives `ids::COURSE_STUDENT`. `auth.users.role` is still there, and the roster view keeps filtering on it.
- Not every filter becomes a class filter. Classify each query before touching it: *students* (`role = 'student'`) and *teachers* (`IN ('teacher', 'assistant')`) read `class`; the assistant count, the roster ordering `CASE m.role WHEN 'teacher' THEN 0 WHEN 'assistant' THEN 1`, the demotion `DELETE ... role = 'teacher'` (`teaching/repo/mod.rs:133`), and what the API shows as a member's role name one specific role, by id.
- The proof the SQL is unchanged is the whole workspace suite plus a conversion test over old-shape rows (direct memberships of each role, a student through a linked group, an excluded student). The golden table never touches SQL.
- About 100 queries in `teaching`, `gradebook`, `final_grades`, `progress`, `assessment`, `content`, `learning` (plugin reads) and `plugins`; list them first (`grep role` in the `repo` files) and ledger each as class or role.

**1b-3, the institution roles (`0066`).**
- `auth.users` gets `kind` from `role` (`student` to `student`, else `staff`); `auth.user_roles (user_id, role_id, role_level = 'institution')` is filled (`admin` to `ids::FULL_ADMIN`, `teacher` to `ids::INSTITUTION_TEACHER`, a student to none); `auth.users.role` and `auth.people.role` go, and `auth.people` gains `kind`.
- `find_session` loads the kind and the institution abilities (the union of the person's institution roles, through `roles.role_abilities_of`) into the `Actor`; the console login, the CLI recovery and the last-admin guard read `full_admin` through the catalog.
- `access::stored` is deleted. `access::role_of(kind, abilities)` stays as the definition of the `role` the API shows until PR 3; `Actor::for_tests(_in)` keep taking a `Role` through a mapping that lives in `test_support.rs`, so the golden table's builders do not change.
- Kind caps (spec section 13): an assignment over the cap is refused by `auth`, and an over-cap ability that reaches the resolver is masked.
- About 25 queries in `auth`, plus `vumlo-cli` (`create admin`, seeds), `learning::people`, `org` (unit candidates), `teaching` (`role <> 'admin'`) and the test helper `test_support::insert_user`. The last full admin stays protected (`lock_active_admins`).
