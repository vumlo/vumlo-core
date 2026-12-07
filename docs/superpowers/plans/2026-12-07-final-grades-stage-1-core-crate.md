# Final Grades Stage 1: Core Crate, Periods, Suggestions, and Published Records Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the `final_grades` crate (layer 11), migration `0061`, period CRUD and presets, pure suggestion engine for `twelve` and `hundred` scales, draft/publish/history persistence, `final_grade.published` event emission, student read endpoints, and server integration tests.

**Architecture:** `backend/crates/learning/final_grades` (package `final-grades`, schema `final_grades`) sits at layer 11 as a sibling of `progress`, reading lower layers only through declared views and `gradebook` public helpers (`course_target`, `period_suggestion_inputs`). `learning`, `plugins`, and `server` sit above layer 11. Unit tests live in `*/tests.rs` (never inline inside source files, AGENTS §12) and server integration tests verify authorization, visibility invariants, and architecture bounds.

**Tech Stack:** Rust 2024, Axum, SQLx (PostgreSQL, offline `.sqlx` metadata), `rust_decimal`, `utoipa`, `garde`.

**Spec:** `docs/superpowers/specs/2026-12-07-final-grades-design.md` (ADR-0100, Stage 1 of 4; branch `feat/final-grades-core` stacked on `release/0.8.0`).

## Global Constraints

- Honor ADR-0031: the system computes and suggests; teachers decide and publish. No auto-published final grades.
- Visibility invariant (CLAUDE.md §6): student-facing queries (`my-final-grades`, `/me/final-grades`) and `final_grades.published_final_grades` NEVER select `draft_*` columns.
- Clean crate boundaries: `final_grades` is at layer 11 (sibling of `progress`); neither `progress` nor `final_grades` may depend on the other or read each other's raw schema tables; `gradebook` never depends on `final_grades`.
- Scale rules: `GradingScale::Twelve` allows integers `1..=12` only (no decimals, no `0`); `GradingScale::Hundred` allows `0..=course_target` (up to 2 decimals); `score` and `status` (`not_attested`, `exempt`, `passed`, `failed`) are mutually exclusive.
- `CourseRole::Assistant` has read-only access (`ViewFinalGrades`), never `ManageFinalGrades`; archived courses refuse writes (`AccessError::Archived`, `409`).
- All verification runs use `CARGO_BUILD_JOBS=2` and check `architecture`, `authorization`, `sqlx prepare --check`, and `--workspace --all-targets --all-features`.

## Review Focus

1. **Draft assignment grades and draft child-period grades never leak into suggestions or student reads:** Suggestions read only `gradebook.published_grades` and `final_grades.published_*`, while surfacing `unpublished_drafts` count to staff (pinned in Task 3, Task 4, Task 5).
2. **`GradingScale::Twelve` rejects `0` and decimals (e.g. `9.5`), and clamps suggestions to `1..=12`:** Half-up rounding (`9.5 -> 10`) applies on both scales; ungraded/empty cells are ignored on `twelve` (pinned in Task 3 & Task 5).
3. **`periods` rollup skips `exempt` children, returns `None` when any non-exempt child lacks a published numeric score, and forbids depth > 1 / cycles:** Tested for `not_attested`, `passed`, `failed`, empty, and all-exempt children (pinned in Task 3 & Task 4).
4. **Deleting a period with grades or referenced by a rollup returns `409`; `Modules` period allows 0 mapped modules and module deletion cascades cleanly:** Preset `school_year` works even on a course with 0 modules yet (pinned in Task 4 & Task 5).
5. **Assistants get `403` on all period/grade writes, former students keep read-only published access, and `final_grade.published` fires only on non-empty publish:** Retraction emits no event (pinned in Task 1, Task 4, Task 5).

---

### Task 1: `events`, `access` actions & `CourseCan`, and `api-types` final-grade DTOs

**Files:**
- Modify: `backend/crates/events/src/model.rs` (`Event::FinalGradePublished { course_id: Uuid, period_id: Uuid, student_id: Uuid }`)
- Modify: `backend/crates/access/src/lib.rs` (`Action::{ViewFinalGrades, ManageFinalGrades, ViewOwnFinalGrades, ViewFormerFinalGrades}`, `CourseCan::manage_final_grades`, `authorize`, `course_can`, `written_course`)
- Modify: `backend/crates/api-types/src/lib.rs` (`CourseCan.manage_final_grades`, `PeriodSourceDto`, `FinalStatusDto`, `PeriodPresetKind`, `GradingPeriodDto`, `CreatePeriodRequest`, `ApplyPeriodPresetRequest`, `UpdatePeriodRequest`, `ReorderPeriodsRequest`, `FinalGradeSuggestionDto`, `FinalGradeCellDto`, `FinalGradeBoardRowDto`, `FinalGradeBoardResponse`, `SaveFinalGradeRequest`, `ApplySuggestedRequest`, `ApplySuggestedResponse`, `PublishFinalGradesRequest`, `FinalGradeHistoryEntryDto`, `StudentPeriodFinalGradeDto`, `MyCourseFinalGradesResponse`, `MyFinalGradesCourseEntryDto`, `MyFinalGradesResponse`)
- Modify: `backend/crates/learning/teaching/src/routes/mod.rs` (`api_can` maps `manage_final_grades`)
- Test: `backend/crates/access/src/tests.rs`
- Test: `backend/crates/events/src/service/tests.rs`

**Interfaces:**
- Produces:
  - `events::Event::FinalGradePublished { course_id: Uuid, period_id: Uuid, student_id: Uuid }` (`"final_grade.published"`, version `1`)
  - `access::Action::{ViewFinalGrades(CourseAccess), ManageFinalGrades(CourseAccess), ViewOwnFinalGrades(CourseAccess), ViewFormerFinalGrades { has_rows: bool }}`
  - `access::CourseCan.manage_final_grades: bool`
  - `api_types` final-grade DTOs listed above (all deriving `ToSchema`, validated with `garde` where appropriate).

- [ ] **Step 1: Write failing tests in `access/src/tests.rs` and `events/src/service/tests.rs`**

Assert:
- `ViewFinalGrades` allows admin, owner, teacher, assistant, and unit grant with `UnitAbility::ViewGrades` across any course status; denies students and unrelated users.
- `ManageFinalGrades` allows admin, owner, teacher, and unit grant with `UnitAbility::Grade`; **denies `CourseRole::Assistant`** (Review Focus #5); returns `AccessError::Archived` on `CourseStatus::Archived`.
- `ViewOwnFinalGrades` allows `CourseRole::Student` on published/archived courses; denies draft courses and staff/admins.
- `ViewFormerFinalGrades { has_rows }` allows iff `has_rows == true`.
- `CourseCan::manage_final_grades` matches `authorize(actor, Action::ManageFinalGrades(access)).is_ok()`.
- `Event::FinalGradePublished` serializes kind `"final_grade.published"` and version `1`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access -p events`
Expected: FAIL (`ViewFinalGrades`, `FinalGradePublished`, etc. missing).

- [ ] **Step 3: Implement `events`, `access`, `teaching::routes::api_can`, and `api-types` DTOs**

Keep `events` payload strictly IDs only (`course_id`, `period_id`, `student_id`). Ensure `api_types::CourseCan` exposes `pub manage_final_grades: bool`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access -p events -p api-types -p teaching`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/events backend/crates/access backend/crates/api-types backend/crates/learning/teaching
git commit -m "feat(access,events,api-types): final grade actions, events, and DTOs (ADR-0100)"
```

---

### Task 2: Migration `0061_final_grades.sql`, `gradebook` helpers, and `architecture.rs` layer 11 rules

**Files:**
- Create: `backend/migrations/0061_final_grades.sql`
- Modify: `backend/crates/learning/gradebook/src/repo/groups.rs` & `backend/crates/learning/gradebook/src/repo.rs` (helper queries for published assignments with `top_module_id` and per-student `has_unpublished_changes` assignment IDs)
- Modify: `backend/crates/learning/gradebook/src/service/groups.rs`, `service.rs`, `lib.rs` (export `course_target`, `period_suggestion_inputs`, `PeriodSuggestionInputs`, `SuggestionAssignment`)
- Modify: `backend/crates/server/tests/architecture.rs` (add `final_grades` `Unit` at layer 11, tighten raw-schema rule to `Some(schema) == unit.schema`, add `"final_grades.published_final_grades"` to `DECLARED_VIEWS`, add sibling check ensuring `progress` and `final_grades` never depend on each other or `learning`)
- Test: `backend/crates/learning/gradebook/src/service/tests.rs`

**Interfaces:**
- Produces:
  - Migration `0061_final_grades.sql`: `final_grades` schema, `periods`, `period_modules`, `period_sources`, `grades`, `grade_history`, `final_grades.published_final_grades` view, and `"Final"` (`whole_course`, `position = 0`) backfill for existing regular courses when `org.installation.mode = 'university'`.
  - `pub async fn gradebook::course_target(conn: &mut PgConnection, scale: GradingScale, course_id: Uuid) -> Result<Option<Decimal>, GradebookError>`
  - `pub async fn gradebook::period_suggestion_inputs(conn: &mut PgConnection, scale: GradingScale, course_id: Uuid) -> Result<PeriodSuggestionInputs, GradebookError>`
    - `PeriodSuggestionInputs { pub settings: Settings, pub groups: Vec<GroupDef>, pub assignments: Vec<SuggestionAssignment>, pub published_scores: HashMap<(Uuid, Uuid), Decimal>, pub unpublished_draft_assignments: HashMap<Uuid, Vec<Uuid>> }`
    - `SuggestionAssignment { pub assignment_id: Uuid, pub top_module_id: Uuid, pub group_key: Option<Uuid>, pub max_points: Decimal, pub is_bonus: bool }`

- [ ] **Step 1: Write failing test in `gradebook/src/service/tests.rs` for `period_suggestion_inputs`**

Test:
- Draft scores on `gradebook.grades` never enter `published_scores`, while their `assignment_id` appears in `unpublished_draft_assignments` for that student (Review Focus #1).
- Unpublished / draft items are excluded from `assignments` and `unpublished_draft_assignments`.
- `course_target` returns `Some(target)` on `Hundred` and `None` on `Twelve`.

- [ ] **Step 2: Run test to verify it fails**

Run: `CARGO_BUILD_JOBS=2 cargo test -p gradebook`
Expected: FAIL (`period_suggestion_inputs` not defined).

- [ ] **Step 3: Write `backend/migrations/0061_final_grades.sql` and implement `gradebook` helpers**

Use `SELECT ... FROM gradebook.grades` inside `gradebook/src/repo.rs` only to compute `has_unpublished_changes` (`draft_score IS DISTINCT FROM published_score OR draft_feedback IS DISTINCT FROM published_feedback`) returning `(student_id, assignment_id)` without ever exposing draft values across the crate boundary. Update `architecture.rs` rules (note: `final_grades` crate files will be created in Task 3/4, so add the `UNITS` entry when creating `learning/final_grades/src` or together in Task 4 — keep `architecture.rs` green at every commit by placing the `UNITS` update right alongside `learning/final_grades/src` in Task 4, or scaffolding `learning/final_grades` here). Best: add `backend/migrations/0061_final_grades.sql` + `gradebook` helpers in this commit, and update `architecture.rs` in Task 4 when `learning/final_grades/src` exists.

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p gradebook`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/migrations/0061_final_grades.sql backend/crates/learning/gradebook
git commit -m "feat(db,gradebook): final_grades migration 0061 and suggestion input helpers (ADR-0100)"
```

---

### Task 3: New `final_grades` crate — Cargo manifest, pure `model.rs`, and pure `suggest.rs`

**Files:**
- Create: `backend/crates/learning/final_grades/Cargo.toml`
- Create: `backend/crates/learning/final_grades/src/lib.rs` (minimal exports for Task 3, expanded in Task 4)
- Create: `backend/crates/learning/final_grades/src/model.rs`
- Create: `backend/crates/learning/final_grades/src/model/tests.rs`
- Create: `backend/crates/learning/final_grades/src/suggest.rs`
- Create: `backend/crates/learning/final_grades/src/suggest/tests.rs`
- Modify: `backend/Cargo.toml` (add `final-grades = { path = "crates/learning/final_grades" }` to `[workspace.dependencies]`)

**Interfaces:**
- Consumes: `gradebook::{Settings, GroupDef, Entry, layout}`, `vumlo_config::GradingScale`, `common::text_enum!`
- Produces:
  - `PeriodSource { WholeCourse, Modules, Periods }`, `FinalStatus { NotAttested, Exempt, Passed, Failed }`, `PeriodPreset { SchoolYear, SingleFinal }`
  - `PeriodTitle::parse(&str)`, `FinalComment::parse(&str)`, `FinalScore::parse(&str, scale: GradingScale, target: Option<Decimal>)`, `FinalGradeInput::validate(...)`
  - `suggest::Suggestion { pub suggested_score: Option<Decimal>, pub raw_suggested: Option<Decimal>, pub passed: Option<bool>, pub unpublished_drafts: u32, pub missing_sources: u32 }`
  - `suggest::compute_period_suggestion(scale: GradingScale, period: &PeriodSpec, student_id: Uuid, inputs: &PeriodSuggestionInputs, child_published: &[ChildPeriodGrade], child_drafts: u32) -> Suggestion`

- [ ] **Step 1: Scaffold `final_grades/Cargo.toml`, `lib.rs`, `model.rs`, `suggest.rs`, and write failing unit tests in `model/tests.rs` and `suggest/tests.rs`**

Cover in tests:
- `FinalScore::parse`: on `Twelve`, accepts `"1"`..`"12"`, rejects `"0"`, `"13"`, `"9.5"`, `"-1"` (Review Focus #2). On `Hundred` with `target = 100` (or custom `120`), accepts `"0"`, `"84.5"`, `"100.00"`, rejects `"100.01"` or `"84.123"`.
- Mutual exclusivity: both `score` and `status` set fails validation; comment-only without score or status fails validation; all-null clears cleanly.
- `suggest::compute_period_suggestion`:
  - `Twelve` `WholeCourse`: ignores empty/ungraded cells, averages graded marks `[9, 10]` -> `raw = 9.50`, `suggested = 10` (half-up); averages `[1, 1]` -> `1`; clamps to `1..=12` (Review Focus #2).
  - `Twelve` `Modules`: counts only assignments under `period.module_ids`; 0 mapped modules or 0 graded marks -> `suggested = None`.
  - `Hundred` `WholeCourse` & `Modules`: calls `gradebook::layout::compute` honoring caps, best-K, practice, bonus, and target; rounds half-up (`84.50 -> 85`, `100.00` capped by `target`); preserves `raw_suggested` and `passed`.
  - `Periods` rollup: `[9, 10]` -> `raw = 9.50, suggested = 10`; `[9, Exempt]` -> `raw = 9.00, suggested = 9`; `[9, NotAttested]` or `[9, None]` -> `suggested = None, missing_sources = 1`; `[Exempt, Exempt]` -> `suggested = None` (Review Focus #3).
  - `unpublished_drafts` reflects only assignments/child periods in this period's scope.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p final-grades`
Expected: FAIL.

- [ ] **Step 3: Implement `model.rs` and `suggest.rs`**

Use `rust_decimal::RoundingStrategy::MidpointAwayFromZero` for half-up integer rounding and 2-decimal `raw_suggested`. Keep zero SQL in both files.

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p final-grades`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/Cargo.toml backend/crates/learning/final_grades
git commit -m "feat(final-grades): domain model and pure suggestion engine (ADR-0100)"
```

---

### Task 4: `final_grades` crate `state.rs`, `repo.rs`, `service.rs`, `routes.rs`, and `architecture.rs`

**Files:**
- Create: `backend/crates/learning/final_grades/src/state.rs` (`FinalGradesState { pub db: PgPool, pub grading_scale: GradingScale, pub mode: InstitutionMode }`)
- Create: `backend/crates/learning/final_grades/src/repo.rs`
- Create: `backend/crates/learning/final_grades/src/service.rs`
- Create: `backend/crates/learning/final_grades/src/service/tests.rs`
- Create: `backend/crates/learning/final_grades/src/routes.rs`
- Modify: `backend/crates/learning/final_grades/src/lib.rs` (export `FinalGradesState`, `router`, public lifecycle/read helpers for `learning`, `FinalGradesError`, domain types)
- Modify: `backend/crates/server/tests/architecture.rs` (register `final_grades` `Unit` at layer 11, tighten schema rule to `Some(schema) == unit.schema`, add `"final_grades.published_final_grades"` to `DECLARED_VIEWS`, add sibling rule for `progress` and `final_grades`)

**Interfaces:**
- Produces in `final_grades`:
  - `pub struct FinalGradesState`
  - `pub fn router<S>() -> OpenApiRouter<S>`
  - Public service functions (called by routes and later Stage 2/3 `learning` flows):
    - `list_periods`, `create_period`, `apply_preset`, `update_period`, `reorder_periods`, `delete_period`
    - `board` (staff `GET /courses/{id}/final-grades`, cursor-paginated over students matching `gradebook` pagination)
    - `save_draft`, `apply_suggested`, `publish_final_grades`, `grade_history`
    - `my_final_grades` (`GET /courses/{id}/my-final-grades`), `me_final_grades` (`GET /me/final-grades`)
    - Internal/flow helpers (no `Actor` check, used in Stage 2/3): `init_default_period(conn, mode, course_id)`, `copy_periods(conn, from_course_id, to_course_id, module_map)`, `has_final_grades_in_course(conn, course_id)`, `purge_course(conn, course_id)`, `published_for_export(conn, course_id)`

- [ ] **Step 1: Write failing service tests in `final_grades/src/service/tests.rs`**

Use `test_support::db_test` (ADR-0036) to verify:
- Preset `school_year` creates `Semester 1` (`modules`, empty `module_ids`), `Semester 2` (`modules`, empty `module_ids`), and `Year` (`periods` referencing both), and returns `409` if any period already exists (Review Focus #4).
- `Periods` rollup refuses self-reference, non-existent period, period from another course, or a `Periods` child (depth > 1), and `PATCH` refuses converting a referenced child period into `Periods` (`409`) (Review Focus #3).
- `DELETE` period returns `409` if `grades` exist or if another period references it (Review Focus #4).
- `save_draft` updates only `draft_*`, writes `'save_draft'` history, leaves `published_*` untouched; `apply_suggested` with `overwrite: false` skips existing drafts while `overwrite: true` replaces them and records `'apply_suggested'`.
- `publish_final_grades` publishes only active students' changed rows, emits `final_grade.published` only when published value becomes non-empty, and emits nothing on retraction (Review Focus #5).
- `my_final_grades` and `me_final_grades` never return `draft_*` values, work for active students and former students with published rows (`ViewFormerFinalGrades`), and return empty/403-404 properly (Review Focus #1 & #5).
- `init_default_period` creates `"Final"` only in `InstitutionMode::University`, and `copy_periods` remaps `module_ids` and `source_period_ids`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p final-grades`
Expected: FAIL.

- [ ] **Step 3: Implement `state.rs`, `repo.rs`, `service.rs`, `routes.rs`, `lib.rs`, and update `architecture.rs`**

Ensure:
- `repo.rs` reads lower layers **only** via declared views (`teaching.course_list`, `teaching.effective_members`, `content.module_list`, `auth.people`, `org.term_list`) and calls `gradebook::{course_target, course_pass_mark, period_suggestion_inputs}` via `service.rs`.
- All admin/unit-grant writes call `events::audit_implicit` in the same transaction (CLAUDE.md §5).
- `GET /me/final-grades` and `GET /courses/{id}/my-final-grades` select `published_*` columns only.

- [ ] **Step 4: Run crate tests and architecture test**

Run:
- `CARGO_BUILD_JOBS=2 cargo test -p final-grades`
- `CARGO_BUILD_JOBS=2 cargo test -p server --test architecture`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/learning/final_grades backend/crates/server/tests/architecture.rs
git commit -m "feat(final-grades): implement periods, suggestions, draft/publish, and student endpoints (ADR-0100)"
```

---

### Task 5: Wire `FinalGradesState` in `server`, add `server/tests/final_grades.rs` & `authorization.rs`, and run Stage 1 gate

**Files:**
- Modify: `backend/crates/server/Cargo.toml` (add `final-grades.workspace = true`)
- Modify: `backend/crates/server/src/app.rs` (`AppState.final_grades: FinalGradesState`, `FromRef`, mount `final_grades::router()`)
- Create: `backend/crates/server/tests/final_grades.rs`
- Modify: `backend/crates/server/tests/authorization.rs` (register all new `/courses/{id}/final-grades...`, `/courses/{id}/my-final-grades`, `/me/final-grades` routes; add period/student fixture context if needed)
- Modify: `backend/.sqlx/*`

**Interfaces:**
- Consumes: `final_grades::{FinalGradesState, router}`
- Produces: Mounted HTTP endpoints under `/api/v1/...` and complete authorization matrix coverage.

- [ ] **Step 1: Wire `FinalGradesState` in `server/Cargo.toml` and `server/src/app.rs`, and write failing tests in `server/tests/final_grades.rs` and `server/tests/authorization.rs`**

Cover end-to-end HTTP flows in `server/tests/final_grades.rs`:
- School preset (`school_year`), assigning modules to Semester 1 & 2, grading assignments (draft vs published), verifying suggestions + `unpublished_drafts`, applying suggestions, publishing Semester 1 & 2, verifying `Year` rollup suggestion, publishing `Year`, and verifying `final_grade.published` outbox rows (and no event on retraction).
- Assistant gets `403` on period/draft/apply/publish mutations while still able to `GET` the board and history; archived course returns `409`.
- Student `my-final-grades` and `/me/final-grades` never expose draft values; former student retains published final-grade visibility.
- `Twelve` scale rejects `0` and `9.5` with `422`.

- [ ] **Step 2: Run targeted integration tests to verify initial failures**

Run: `CARGO_BUILD_JOBS=2 cargo test -p server --test final_grades --test authorization`
Expected: FAIL until any remaining route/authz/ctx issues are fixed.

- [ ] **Step 3: Fix any issues and run `cargo sqlx prepare`**

Run: `CARGO_BUILD_JOBS=2 cargo sqlx prepare --workspace --all-features -- --all-targets`

- [ ] **Step 4: Run Stage 1 verification gate**

Run (one at a time with `CARGO_BUILD_JOBS=2`):
- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test -p final-grades`
- `cargo test -p server --test final_grades --test architecture --test authorization`
- `cargo sqlx prepare --workspace --check -- --all-targets`
- `SQLX_OFFLINE=true cargo check --workspace --all-targets --all-features`
Expected: PASS across all checks.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/server backend/.sqlx
git commit -m "test(server): wire final_grades router and add integration & authz tests (ADR-0100)"
```
