# Progress Stage 3: Plugin Events and `progress:read` Endpoint Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Plugins on protocol `api = "2"` can subscribe to `activity.completed` and `course.completed` (course-scoped, IDs only) and read per-student course progress via `GET /api/v1/plugin-api/courses/{id}/progress` under the new `progress:read` scope, with OpenAPI regenerated for the follow-up `vumlo-plugins` SDK PR.

**Architecture:** Extend `access::Scope` with `ProgressRead` (`"progress:read"`), add `"activity.completed"` and `"course.completed"` to `plugins::SUBSCRIBABLE` (keeping `"course.progress_recheck"` strictly internal), add `learning::plugin_read::course_progress` reading active students and progress summaries from `progress`/`teaching`/`content` declared views, expose `GET /plugin-api/courses/{id}/progress` in `plugins/src/routes/reads.rs`, and regenerate `web/openapi.json`.

**Tech Stack:** Rust 2024, Axum, SQLx, `utoipa`, OpenAPI 3.1.

**Spec:** `docs/superpowers/specs/2026-12-02-progress-completion-design.md` (ADR-0099, Stage 3 of 4; branch `feat/progress-plugins` stacked on `feat/progress-course-completion`).

## Global Constraints

- Additive to plugin protocol `api = "2"` (do NOT bump `API_VERSION`).
- Event payloads and plugin read responses carry IDs and counts/timestamps only — never student names, emails, or draft scores.
- Course-grant scoping (`authorize_plugin_course`) applies uniformly: unknown course -> `404`; outside grant or missing `progress:read` scope -> `403`; events delivered only to enabled plugins subscribed to the event whose `CourseScope` reaches `course_id`.
- `course.progress_recheck` is internal only and must NEVER appear in `plugins::SUBSCRIBABLE`.
- All verification runs use `CARGO_BUILD_JOBS=2` and check `architecture`, `authorization`, `sqlx prepare --check`, and `--workspace --all-targets --all-features`.

## Review Focus

1. **Plugin without course grant gets `403` on `/plugin-api/courses/{id}/progress` and never receives `activity.completed` / `course.completed` for that course:** Verified for both `CourseScope::Only` and `CourseScope::All` (pinned in Task 3).
2. **Plugin without `progress:read` scope gets `403`:** Verified even when the plugin holds `grades:read` and `All` courses (pinned in Task 3).
3. **`course.progress_recheck` is never delivered to any plugin or accepted in a manifest:** Verified by `plugins/src/tests.rs` and delivery tests (pinned in Task 1 & Task 3).
4. **Disabled or former students are absent from `GET /plugin-api/courses/{id}/progress`:** Only active students on `teaching.effective_members` (`role = 'student'`) appear, sorted and cursor-paginated over `student_id` (pinned in Task 2 & Task 3).
5. **No PII or draft data leaks and `mode === "off"` returns `0/0, false, null`:** Response has `Cache-Control: no-store` and contains only `student_id`, `completed_count`, `total_count`, `course_completed`, `completed_at` (pinned in Task 2 & Task 3).

---

### Task 1: `access::Scope::ProgressRead` and `plugins::SUBSCRIBABLE`

**Files:**
- Modify: `backend/crates/access/src/plugin.rs:15-68` (`Scope::ProgressRead`, `Scope::ALL`)
- Modify: `backend/crates/access/src/tests.rs` (scope parsing tests)
- Modify: `backend/crates/plugins/src/model.rs:21-31` (`SUBSCRIBABLE` adds `"activity.completed"`, `"course.completed"`)
- Modify: `backend/crates/plugins/src/tests.rs:100-125` (assert `"course.progress_recheck"` is NOT in `SUBSCRIBABLE`)

**Interfaces:**
- Produces:
  - `access::Scope::ProgressRead` (`"progress:read"`)
  - `plugins::SUBSCRIBABLE` containing `"activity.completed"` and `"course.completed"` (11 items total)

- [ ] **Step 1: Write failing tests in `access/src/tests.rs` and `plugins/src/tests.rs`**

Assert:
- `"progress:read"` parses to `Scope::ProgressRead` and appears in `Scope::ALL`.
- `SUBSCRIBABLE` includes `"activity.completed"` and `"course.completed"`, and excludes `"course.progress_recheck"` alongside `"grade.publication_changed"` and `"group.members_changed"` (Review Focus #3).

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access -p plugins`
Expected: FAIL.

- [ ] **Step 3: Add `Scope::ProgressRead` and update `plugins::SUBSCRIBABLE`**

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access -p plugins`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/access backend/crates/plugins/src/model.rs backend/crates/plugins/src/tests.rs
git commit -m "feat(access,plugins): add progress:read scope and completion events to SUBSCRIBABLE (ADR-0099)"
```

---

### Task 2: `learning::plugin_read::course_progress`, `api_types::PluginStudentProgress`, and `GET /plugin-api/courses/{id}/progress`

**Files:**
- Modify: `backend/crates/api-types/src/lib.rs` (add `PluginStudentProgress`)
- Modify: `backend/crates/learning/flows/src/plugin_read/{model.rs,repo.rs,service.rs}` (add `PluginStudentProgress` and `course_progress(conn, caller, course_id, page)`)
- Modify: `backend/crates/plugins/src/routes/reads.rs:25-56` (add `get_course_progress` route at `/plugin-api/courses/{id}/progress`)
- Test: `backend/crates/learning/flows/src/plugin_read/tests.rs`

**Interfaces:**
- Consumes: `access::{Scope::ProgressRead, authorize_plugin, authorize_plugin_course}`, `progress::course_mode`
- Produces:
  - `api_types::PluginStudentProgress { pub student_id: Uuid, pub completed_count: i64, pub total_count: i64, pub course_completed: bool, pub completed_at: Option<DateTime<Utc>> }`
  - `learning::plugin_read::course_progress(conn: &mut PgConnection, caller: &PluginCaller, course_id: Uuid, page: PluginPage) -> Result<PluginList<PluginStudentProgress>, PluginReadError>`
  - Route `GET /plugin-api/courses/{id}/progress` returning `Reply<Page<PluginStudentProgress>>` with `Cache-Control: no-store`.

- [ ] **Step 1: Write failing tests in `learning/flows/src/plugin_read/tests.rs`**

Verify:
- Cursor pagination over `student_id` (ascending UUID) returns exact pages with no duplicates or omissions.
- Former and disabled students are excluded (Review Focus #4).
- `mode === "off"` returns `completed_count: 0, total_count: 0, course_completed: false, completed_at: None` (Review Focus #5).
- `404` when `course_id` does not exist; `403` when outside `CourseScope` or missing `ProgressRead`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p learning plugin_read`
Expected: FAIL.

- [ ] **Step 3: Implement `PluginStudentProgress`, `learning::plugin_read::course_progress`, and `plugins::routes::reads::get_course_progress`**

Note: In `learning::plugin_read::service::course_progress`:
1. Call `authorize_plugin(caller, Scope::ProgressRead)?`.
2. Call `course_must_exist(conn, course_id).await?` (404 if absent — or `authorize_plugin_course` after existence check; check existing `plugin_read` convention in `service.rs` so `404` vs `403` order matches ADR-0074!).
3. Read active student rows (`teaching.effective_members` where `role = 'student'`), `progress.course_settings`, `progress.course_completions`, and visible tracked counts from `content.item_list` / `content.module_list` / `content.fact_list`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p learning -p plugins`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/api-types backend/crates/learning/flows/src/plugin_read backend/crates/plugins/src/routes/reads.rs
git commit -m "feat(plugins,learning): add GET /plugin-api/courses/{id}/progress endpoint (ADR-0099)"
```

---

### Task 3: Server integration tests (`plugin_events.rs`, `authorization.rs`), OpenAPI export, and `vumlo-plugins` handoff check

**Files:**
- Modify: `backend/crates/server/tests/plugin_events.rs` (test `activity.completed` and `course.completed` delivery, course-grant scoping, `course.progress_recheck` exclusion, and `GET /plugin-api/courses/{id}/progress`)
- Modify: `backend/crates/server/tests/authorization.rs` (register `GET /plugin-api/courses/{id}/progress` with user/plugin authz checks)
- Modify: `backend/.sqlx/*`
- Modify: `web/openapi.json` (regenerated from server OpenAPI export, if backend OpenAPI script is run here or at start of Stage 4; regenerate `web/openapi.json` here so Stage 3 leaves `openapi.json` matching the server!)

- [ ] **Step 1: Write failing integration tests in `server/tests/plugin_events.rs` and update `authorization.rs`**

Cover Review Focus #1–#5 end-to-end through the HTTP router and outbox delivery worker.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p server --test plugin_events --test authorization`
Expected: FAIL.

- [ ] **Step 3: Fix any routing/OpenAPI/test assertions and regenerate `.sqlx` and `web/openapi.json`**

Check how `web/openapi.json` is exported (`grep -rn "openapi.json" backend/`), run it, and run `cargo sqlx prepare --workspace -- --all-targets`.

- [ ] **Step 4: Run Stage 3 verification gate**

Run (one command at a time, `CARGO_BUILD_JOBS=2`):
- `cargo sqlx prepare --workspace --check -- --all-targets`
- `cargo sqlx prepare --workspace --check -- --all-targets --all-features`
- `SQLX_OFFLINE=true cargo check --workspace --all-targets --all-features`
- `cargo test -p plugins --no-run`
- `cargo test -p server --test architecture --test authorization --test plugin_events`
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/server backend/.sqlx web/openapi.json
git commit -m "test(server): verify progress plugin events, progress:read scope, and OpenAPI (ADR-0099)"
```

> **Follow-up in `vumlo-plugins` (separate repository PR, after Stage 3 merges):**
> - Update `vumlo_plugins/testing/openapi_plugin_api.json` from `web/openapi.json`.
> - Add `"activity.completed"` and `"course.completed"` to `vumlo_plugins/manifest.py` `SUBSCRIBABLE`, and `"progress:read"` to `SCOPES`.
> - Add `PluginClient.course_progress(course_id, *, cursor=None, limit=...)` to `vumlo_plugins/client.py` and matching `FakeCore` support in `vumlo_plugins/testing/fakecore.py`.
> - Update `tests/test_manifest.py`, `tests/test_client.py`, and `tests/test_fake_core_contract.py` and run `uv run pytest`.
