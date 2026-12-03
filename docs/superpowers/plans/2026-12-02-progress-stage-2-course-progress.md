# Progress Stage 2: `progress` Crate, Course Completion, and Re-evaluation Worker Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Courses compute and store student course completion under `all_tracked`, `all_tracked_and_pass_mark`, or `off`, emit `course.completed` once per student/course, re-evaluate courses asynchronously on teacher/roster edits via `course.progress_recheck`, and serve `completion-settings`, `my-progress`, and the staff `progress` matrix API.

**Architecture:** Add a new `progress` crate (`backend/crates/learning/progress`, schema `progress`) at layer 11 (`teaching < content < assessment < gradebook < progress < learning`). `progress` reads only declared views (`teaching.course_list`, `teaching.effective_members`, `content.module_list`, `content.item_list`, `content.fact_list`, `gradebook.published_grades`) plus `gradebook` layout helpers, owns `progress.course_settings` and `progress.course_completions`, and exposes the HTTP routes. `learning` flows coordinate `PUT /courses/{id}/gradebook/settings` (enforcing `409` if clearing `pass_mark` while `all_tracked_and_pass_mark` is active), sync single-student course re-evaluation, the `course.progress_recheck` outbox worker handler, lifecycle delete/template copy, and `rebuild_facts`.

**Tech Stack:** Rust 2024, Axum, SQLx (PostgreSQL, offline `.sqlx` metadata), `rust_decimal`, `utoipa`.

**Spec:** `docs/superpowers/specs/2026-12-02-progress-completion-design.md` (ADR-0099, Stage 2 of 4; branch `feat/progress-course-completion` stacked on `feat/progress-item-policies`).

## Global Constraints

- Completion is always derived from `CompletionPolicy` and course settings — never emitted directly from `submission.submitted`.
- Clean crate boundaries: `progress` sits at layer 11 (`gradebook < progress < learning`); reads lower schemas only through declared views; writes only `progress.*`.
- Lock order: always acquire `content::lock_facts` before `progress` row locks (`(course_id, student_id)`) so concurrent writers never deadlock.
- Strict `pass_mark` coupling: `all_tracked_and_pass_mark` requires `GradingScale::Hundred` and `pass_mark.is_some()` (`422`); clearing `pass_mark` while `all_tracked_and_pass_mark` is active returns `409 Conflict`.
- `completed_announced_at` on `progress.course_completions` is monotonic and set only for active students on regular `published` courses; `draft` and `template` courses are never evaluated or backfilled, and `archived` courses keep their stored completions read-only.
- Verification runs use `CARGO_BUILD_JOBS=2`, per-crate `--no-run`, `--workspace --all-targets --all-features`, `sqlx prepare --check`, `architecture`, and `authorization`.

## Review Focus

1. **Course with 0 published tracked items never completes:** Even under `all_tracked`, a course whose items are all `draft`, future-scheduled, or `completion_policy = 'none'` returns `course_completed: false` and emits no `course.completed` (pinned in Task 4).
2. **Strict `pass_mark` coupling (`422` and `409`):** Setting `all_tracked_and_pass_mark` on `twelve` scale or without `pass_mark` fails with `422`; clearing `pass_mark` via `PUT /courses/{id}/gradebook/settings` while `all_tracked_and_pass_mark` is active fails with `409` (pinned in Task 5 & Task 6).
3. **Teacher deleting or unpublishing the last unfinished item triggers `course.progress_recheck` and emits `course.completed` once for active students only:** Former/disabled students and teachers on the course receive nothing (pinned in Task 6).
4. **Student completes course → teacher adds new tracked item → student completes new item → `course.completed` still fires only once:** Adding the new item clears `completed_at` (live truth), while `completed_announced_at` stays set so completing the new item restores `completed_at` without a second event (pinned in Task 6).
5. **`vumlo-cli facts rebuild` restores `progress.course_completions` silently and `draft`/`archived` rules hold:** Rebuilding restores `completed_at` and stamps `completed_announced_at` without emitting events; `draft` courses never complete or backfill (pinned in Task 6).

---

### Task 1: `events` (`CourseCompleted`, `CourseProgressRecheck`), `access` (`ViewProgress`, `ViewOwnProgress`, `ManageProgress`, `CourseCan.manage_progress`), and `api-types` progress DTOs

**Files:**
- Modify: `backend/crates/events/src/model.rs` (`CourseCompleted`, `CourseProgressRecheck`)
- Modify: `backend/crates/access/src/lib.rs` (`Action::{ViewOwnProgress, ViewProgress, ManageProgress}`, `CourseCan::manage_progress`, `authorize`, `course_can`)
- Modify: `backend/crates/api-types/src/lib.rs` (`CourseCan.manage_progress`, `CompletionMode`, `CompletionSettingsDto`, `UpdateCompletionSettingsRequest`, `MyProgress`, `CourseProgressMatrix`, `ProgressItemColumn`, `ProgressStudentRow`, `ProgressCell`, `CourseProgressQuery`, `ProgressFilterStatus`)
- Modify: `backend/crates/learning/teaching/src/routes/mod.rs:200-210` (`api_can` maps `manage_progress`)
- Test: `backend/crates/access/src/tests.rs`
- Test: `backend/crates/events/src/service/tests.rs`

**Interfaces:**
- Produces:
  - `events::Event::CourseCompleted { course_id: Uuid, student_id: Uuid }` (`"course.completed"`, v1)
  - `events::Event::CourseProgressRecheck { course_id: Uuid }` (`"course.progress_recheck"`, v1, internal only)
  - `access::Action::{ViewOwnProgress(CourseAccess), ViewProgress(CourseAccess), ManageProgress(CourseAccess)}`
  - `access::CourseCan.manage_progress: bool`
  - `api_types::{CompletionMode, CompletionSettingsDto, UpdateCompletionSettingsRequest, MyProgress, CourseProgressMatrix, ProgressItemColumn, ProgressStudentRow, ProgressCell, CourseProgressQuery, ProgressFilterStatus}`

- [ ] **Step 1: Write failing tests in `access/src/tests.rs` and `events/src/service/tests.rs`**

Test:
- `ViewOwnProgress`: allowed only for `CourseRole::Student` when `status.is_open_to_students()`; denied for teachers, assistants, admins, unit viewers, and draft courses.
- `ViewProgress`: allowed for admin, course staff (teacher + assistant), and unit grant with `UnitAbility::ViewGrades` (in any course status).
- `ManageProgress`: allowed for admin, course staff (including assistant), unit grant with `UnitAbility::EditContent` or `UnitAbility::ManageCourses`; returns `AccessError::Archived` on `CourseStatus::Archived`.
- `CourseCan::manage_progress` matches `authorize(..., Action::ManageProgress(..)).is_ok()`.
- `CourseCompleted` and `CourseProgressRecheck` event kinds, versions, and payloads.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access -p events`
Expected: FAIL (`ViewProgress`, `CourseCompleted`, etc. missing).

- [ ] **Step 3: Implement events, access actions/CourseCan, `teaching::routes::api_can`, and `api-types` progress DTOs**

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access -p events -p api-types -p teaching`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/events backend/crates/access backend/crates/api-types backend/crates/learning/teaching
git commit -m "feat(access,events,api-types): progress actions, events, and DTOs (ADR-0099)"
```

---

### Task 2: Migration `0060_progress.sql` and `gradebook` published-total helper

**Files:**
- Create: `backend/migrations/0060_progress.sql`
- Modify: `backend/crates/learning/gradebook/src/service/groups.rs` (`published_student_totals`, `course_pass_mark`)
- Modify: `backend/crates/learning/gradebook/src/service.rs` & `backend/crates/learning/gradebook/src/lib.rs` (re-export helper)
- Test: `backend/crates/learning/gradebook/src/layout/tests.rs`

**Interfaces:**
- Produces:
  - Migration `0060_progress.sql`: `CREATE SCHEMA progress`, `progress.course_settings`, `progress.course_completions`, silent backfill for active students on regular courses (`status IN ('published', 'archived')`) meeting `all_tracked` with `>= 1` visible tracked item.
  - `pub async fn gradebook::course_pass_mark(conn: &mut PgConnection, scale: GradingScale, course_id: Uuid) -> Result<Option<Decimal>, GradebookError>`
  - `pub async fn gradebook::published_totals(conn: &mut PgConnection, scale: GradingScale, course_id: Uuid) -> Result<HashMap<Uuid, Decimal>, GradebookError>` (computes each student's published total using `gradebook::layout::summarize` over `gradebook.published_grades` — never draft grades; returns empty map on `GradingScale::Twelve`).

- [ ] **Step 1: Write failing test for `published_totals` ignoring draft grades**

Add a unit/service test verifying draft grades never contribute to `published_totals` and `GradingScale::Twelve` returns empty.

- [ ] **Step 2: Run test to verify it fails**

Run: `CARGO_BUILD_JOBS=2 cargo test -p gradebook`
Expected: FAIL (`published_totals` not defined).

- [ ] **Step 3: Write `backend/migrations/0060_progress.sql` and implement `course_pass_mark` + `published_totals` in `gradebook`**

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p gradebook`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/migrations/0060_progress.sql backend/crates/learning/gradebook
git commit -m "feat(db,gradebook): progress schema migration 0060 and published total helper (ADR-0099)"
```

---

### Task 3: New `progress` crate (layer 11) — state, model, repo, service, and HTTP routes

**Files:**
- Create: `backend/crates/learning/progress/Cargo.toml`
- Create: `backend/crates/learning/progress/src/{lib.rs,state.rs,model.rs,repo.rs,service.rs,routes.rs}`
- Create: `backend/crates/learning/progress/src/model/tests.rs`
- Modify: `backend/Cargo.toml` (add `progress = { path = "crates/learning/progress" }` to `[workspace.dependencies]`)
- Modify: `backend/crates/server/tests/architecture.rs:108-180` (insert `progress` unit at layer 11, shift `learning` -> 12, `plugins` -> 13, `server` -> 14, add `"progress"` to `MODULES`)

**Interfaces:**
- Consumes: `teaching`, `content`, `gradebook::{course_pass_mark, published_totals}`, `access`, `events`, `api_types`, `vumlo_config::GradingScale`
- Produces:
  - `progress::ProgressState { pub db: PgPool, pub grading_scale: GradingScale }`
  - `progress::router<S>() -> OpenApiRouter<S>` serving:
    - `GET /courses/{id}/completion-settings`
    - `PUT /courses/{id}/completion-settings`
    - `GET /courses/{id}/my-progress`
    - `GET /courses/{id}/progress`
  - `progress::CompletionMode` (`AllTracked | AllTrackedAndPassMark | Off`)
  - `progress::course_mode(conn: &mut PgConnection, course_id: Uuid) -> Result<CompletionMode, ProgressError>`
  - `progress::evaluate_student(conn: &mut PgConnection, scale: GradingScale, course_id: Uuid, student_id: Uuid) -> Result<(), ProgressError>` (sync course evaluation for one student, emitting `CourseCompleted` once on regular `published` courses)
  - `progress::recheck_course(conn: &mut PgConnection, scale: GradingScale, course_id: Uuid) -> Result<(), ProgressError>` (re-evaluates all visible items' unannounced completions + all active students' course completion on regular `published` courses, emitting `ActivityCompleted` / `CourseCompleted` once)
  - `progress::rebuild_course(conn: &mut PgConnection, scale: GradingScale, course_id: Option<Uuid>) -> Result<(), ProgressError>` (rebuilds `completed_at` and silently stamps `completed_announced_at` without emitting events)
  - `progress::copy_settings(conn: &mut PgConnection, from_course_id: Uuid, to_course_id: Uuid) -> Result<(), ProgressError>`
  - `progress::purge_course(conn: &mut PgConnection, course_id: Uuid) -> Result<(), ProgressError>`

- [ ] **Step 1: Write failing pure logic tests in `progress/src/model/tests.rs` and architecture test**

Test course completion evaluation helper (`is_course_complete(mode, tracked_count, completed_count, pass_mark, current_total)`):
- `tracked_count == 0` -> `false` even when `completed_count == 0` and `mode == AllTracked`
- `AllTracked` with `completed_count == tracked_count > 0` -> `true`
- `AllTrackedAndPassMark` with `total < pass_mark` -> `false`; `total >= pass_mark` -> `true`
- `Off` -> always `false`

- [ ] **Step 2: Create `progress` crate skeleton and run `cargo test -p progress` to verify failing test before implementation**

Run: `CARGO_BUILD_JOBS=2 cargo test -p progress`
Expected: FAIL (`is_course_complete` unimplemented).

- [ ] **Step 3: Implement `progress` crate (`repo.rs` using declared views only, `service.rs`, `routes.rs`, `lib.rs`) and update `architecture.rs`**

Ensure:
- `GET /courses/{id}/completion-settings` uses `Action::ViewCourse`.
- `PUT /courses/{id}/completion-settings` uses `Action::ManageProgress`, checks `GradingScale::Hundred` + `pass_mark.is_some()` for `AllTrackedAndPassMark` (`422` on `mode`), audits `course.completion_settings` via `events::audit_implicit`, and emits `Event::CourseProgressRecheck { course_id }`.
- `GET /courses/{id}/my-progress` uses `Action::ViewOwnProgress`.
- `GET /courses/{id}/progress` uses `Action::ViewProgress`, supports `q` & `status` filtering, sets `pass_mark`/`current_total`/`pass_mark_met` to `None` unless `mode == AllTrackedAndPassMark`, and handles `mode == Off` cleanly per spec.

- [ ] **Step 4: Run `cargo test -p progress` and `cargo test -p server --test architecture`**

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/Cargo.toml backend/crates/learning/progress backend/crates/server/tests/architecture.rs
git commit -m "feat(progress): add progress crate with course completion and matrix API (ADR-0099)"
```

---

### Task 4: `learning` flows — sync & async evaluation, `pass_mark` guard, lifecycle, and `rebuild_facts`

**Files:**
- Modify: `backend/crates/learning/flows/Cargo.toml` (add `progress.workspace = true`)
- Create: `backend/crates/learning/flows/src/progress_recheck.rs` (`event_handlers` for `course.progress_recheck` and `enrollment.changed` -> recheck)
- Modify: `backend/crates/learning/flows/src/lib.rs` (merge `progress_recheck::event_handlers(pool, scale)` into `learning::event_handlers`)
- Modify: `backend/crates/learning/flows/src/facts/service.rs` (`sync_pair` evaluates item + course completion; `rebuild_facts` calls `progress::rebuild_course`)
- Modify: `backend/crates/learning/flows/src/items/service.rs` (`mark_done`, `unmark_done` flow calling `progress::evaluate_student`; `create_item`, `update_item`, `delete_item`, `delete_module` emitting `CourseProgressRecheck`; move `mark_done`/`unmark_done` routes or expose flow so `content` stays below `progress` — author note: keep HTTP path `PUT/DELETE /items/{id}/completion` intact by moving those two route handlers from `content/routes.rs` to `flows/items/routes.rs`, or calling an injected callback; moving the two route handlers to `flows/items` keeps `content` cleanly below `progress` with zero upward dependency!)
- Modify: `backend/crates/learning/flows/src/courses/service/lifecycle.rs` (`publish` emits `CourseProgressRecheck`; `delete` calls `progress::purge_course`; `make_template`/`create_from_template` call `progress::copy_settings`)
- Modify: `backend/crates/learning/flows/src/courses/service/` & `routes/` (`update_gradebook_settings` flow for `PUT /courses/{id}/gradebook/settings`, moving the route handler from `gradebook/routes/groups.rs` to `flows/courses` or keeping `gradebook` route calling `flows`? `gradebook` cannot depend on `learning`, so moving `put_settings` route from `gradebook/routes/groups.rs` to `learning/flows/src/courses/routes/` keeps the exact URL `/courses/{id}/gradebook/settings` and preserves strict downward layering!)
- Modify: `backend/crates/learning/content/src/service.rs` (`publish_item`, `publish_module`, `publish_revision`, and `announce_visible` emit `CourseProgressRecheck { course_id }` when items become newly visible — `events` is at layer 2 so `content` can emit `Event::CourseProgressRecheck` directly!)
- Modify: `backend/crates/learning/gradebook/src/service/groups.rs` (`save_group`, `delete_group`, `place` emit `Event::CourseProgressRecheck { course_id }` when `settings` / layout changes)
- Modify: `backend/crates/vumlo-cli/src/facts_cmd.rs` & `vumlo-cli/src/runtime.rs` (pass `GradingScale` to `learning::rebuild_facts`)

**Interfaces:**
- Consumes: `progress::{course_mode, evaluate_student, recheck_course, rebuild_course, copy_settings, purge_course}`
- Produces:
  - `learning::event_handlers(pool: PgPool, scale: GradingScale) -> Handlers` (handles `group.members_changed`, `course.progress_recheck`, and `enrollment.changed`)
  - `learning::subscribers(scale: GradingScale) -> events::Subscribers`
  - `learning::rebuild_facts(conn: &mut PgConnection, scale: GradingScale, course_id: Option<Uuid>) -> Result<(), LearningError>`
  - `learning::courses::update_gradebook_settings(...)` refusing `409 Conflict` when clearing `pass_mark` while `progress::course_mode == AllTrackedAndPassMark`

- [ ] **Step 1: Write failing tests in `learning/flows/src/tests.rs` (or a new `flows/src/progress_tests.rs`)**

Test:
- Clearing `pass_mark` while `all_tracked_and_pass_mark` is active returns `LearningError::PassMarkRequiredForCompletion` (`409`).
- `sync_pair` after grade publish evaluates both item completion and course completion.
- `mark_done` / `unmark_done` flow updates both item completion and course completion.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p learning`
Expected: FAIL.

- [ ] **Step 3: Implement `learning` flows, move `put_settings` & `mark_done`/`unmark_done` routes to `learning` flows (same URLs & OpenAPI paths), wire `CourseProgressRecheck` emission & worker handler, and update `vumlo-cli`**

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p learning -p vumlo-cli`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/learning backend/crates/vumlo-cli
git commit -m "feat(learning): wire course completion flows, pass_mark guard, and recheck worker (ADR-0099)"
```

---

### Task 5: Wire `ProgressState` in `server` and add end-to-end integration tests (`server/tests/progress.rs`, `authorization.rs`)

**Files:**
- Modify: `backend/crates/server/Cargo.toml` (add `progress.workspace = true`)
- Modify: `backend/crates/server/src/app.rs` (add `pub progress: ProgressState`, `FromRef<AppState> for ProgressState`, merge `progress::router()`, pass `grading_scale` to `learning::subscribers` and `learning::event_handlers`)
- Modify: `backend/crates/server/tests/authorization.rs` (add `GET /courses/{id}/completion-settings`, `PUT /courses/{id}/completion-settings`, `GET /courses/{id}/my-progress`, `GET /courses/{id}/progress`)
- Create: `backend/crates/server/tests/progress.rs`
- Modify: `backend/.sqlx/*` (update offline query metadata)

**Interfaces:**
- Consumes: `progress::{ProgressState, router}`, `learning::{subscribers, event_handlers}`

- [ ] **Step 1: Write failing integration tests in `backend/crates/server/tests/progress.rs` and `authorization.rs`**

Cover every Review Focus case:
1. Course with 0 tracked published items never completes (`course_completed == false`, no event).
2. Setting `all_tracked_and_pass_mark` on `twelve` scale or without `pass_mark` returns `422`; clearing `pass_mark` while active returns `409`; passing `pass_mark` with published grades completes course and emits `course.completed` once (draft grades do not).
3. Teacher deleting/unpublishing last unfinished item triggers `course.progress_recheck` (run `events::process_once` in test) and emits `course.completed` once for active students only (not teachers or former/disabled students).
4. Student completes course -> teacher adds new tracked item -> student sees `course_completed: false` -> student completes new item -> `course_completed: true` again without a second `course.completed` event.
5. `learning::rebuild_facts` on a wiped `progress.course_completions` row restores `completed_at` and stamps `completed_announced_at` with zero emitted events; `draft` courses never complete.
6. Staff matrix (`GET /courses/{id}/progress`) filters by `q` and `status`, respects `mode == "off"`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p server --test progress --test authorization`
Expected: FAIL (server doesn't mount `progress::router()` yet).

- [ ] **Step 3: Wire `ProgressState` and `progress::router()` in `server/src/app.rs`, register routes in `authorization.rs`, and run `sqlx prepare`**

- [ ] **Step 4: Run Stage 2 verification gate**

Run (one command at a time, `CARGO_BUILD_JOBS=2`):
- `cargo sqlx prepare --workspace -- --all-targets`
- `cargo sqlx prepare --workspace --check -- --all-targets`
- `cargo sqlx prepare --workspace --check -- --all-targets --all-features`
- `SQLX_OFFLINE=true cargo check --workspace --all-targets --all-features`
- `cargo test -p progress --no-run`
- `cargo test -p learning --no-run`
- `cargo test -p server --test architecture --test authorization --test progress --test facts`
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/server backend/.sqlx
git commit -m "feat(server): mount progress router, worker, and stage 2 tests (ADR-0099)"
```
