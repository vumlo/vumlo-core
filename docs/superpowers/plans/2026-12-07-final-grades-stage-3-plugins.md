# Final Grades Stage 3: Plugin Events (`final_grade.published`) and `final_grades:read` Endpoint Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Plugins on protocol `api = "2"` can subscribe to `final_grade.published` (course-scoped, IDs only) and read published course final grades via `GET /api/v1/plugin-api/courses/{id}/final-grades` under the new `final_grades:read` scope, with OpenAPI regenerated for the follow-up `vumlo-plugins` SDK PR.

**Architecture:** Extend `access::Scope` with `FinalGradesRead` (`"final_grades:read"`), add `"final_grade.published"` to `plugins::SUBSCRIBABLE`, add `learning::plugin_read::course_final_grades` reading only `final_grades.published_final_grades`, `final_grades.periods`, and `teaching.effective_members`, mount `GET /plugin-api/courses/{id}/final-grades` in `plugins/src/routes/reads.rs`, and regenerate `web/openapi.json`.

**Tech Stack:** Rust 2024, Axum, SQLx, `utoipa`, OpenAPI 3.1.

**Spec:** `docs/superpowers/specs/2026-12-07-final-grades-design.md` (ADR-0100, Stage 3 of 4; branch `feat/final-grades-plugins` stacked on `feat/final-grades-flows-export`).

## Global Constraints

- Additive to plugin protocol `api = "2"` (do NOT bump `API_VERSION`).
- Event payloads (`final_grade.published`) contain IDs only (`course_id`, `period_id`, `student_id`); plugin reads contain published values only (`score`, `status`, `comment`, `published_at`) — never `draft_*` values, never student names or emails.
- Course-grant scoping (`authorize_plugin_course`) applies uniformly: unknown course -> `404`; outside grant or missing `final_grades:read` scope -> `403`; events delivered only to enabled plugins subscribed to `final_grade.published` whose `CourseScope` reaches `course_id`.
- `final_grades.published_final_grades` is the declared view read by `learning::plugin_read` (verified by `architecture.rs`).
- All verification runs use `CARGO_BUILD_JOBS=2` and check `architecture`, `authorization`, `sqlx prepare --check`, and `--workspace --all-targets --all-features`.

## Review Focus

1. **Plugin without course grant gets `403` on `/plugin-api/courses/{id}/final-grades` and never receives `final_grade.published` for that course:** Verified for both `CourseScope::Only` and `CourseScope::All` (pinned in Task 3).
2. **Plugin without `final_grades:read` scope gets `403`:** Verified even when the plugin holds `grades:read` and `All` courses (pinned in Task 3).
3. **Draft final grades never appear in `GET /plugin-api/courses/{id}/final-grades` and never emit `final_grade.published`:** Only published non-empty final grades appear; retraction emits no event (pinned in Task 2 & Task 3).
4. **Cursor pagination (`?cursor=&limit=&updated_since=`) over `(published_at, period_id, student_id)` returns exact pages without duplicates or omissions:** Tested across multi-period courses (pinned in Task 2).
5. **Response sends `Cache-Control: no-store` and contains zero student PII (`name`, `surname`, `email`):** Verified in `plugin_events.rs` and `authorization.rs` (pinned in Task 3).

---

### Task 1: `access::Scope::FinalGradesRead` and `plugins::SUBSCRIBABLE`

**Files:**
- Modify: `backend/crates/access/src/plugin.rs` (`Scope::FinalGradesRead`, `Scope::ALL`)
- Modify: `backend/crates/access/src/tests.rs` (scope parsing tests)
- Modify: `backend/crates/plugins/src/model.rs` (`SUBSCRIBABLE` adds `"final_grade.published"`, 12 items `<= MAX_SUBSCRIPTIONS` 16)
- Modify: `backend/crates/plugins/src/tests.rs` (assert `"final_grade.published"` is in `SUBSCRIBABLE`)

**Interfaces:**
- Produces:
  - `access::Scope::FinalGradesRead` (`"final_grades:read"`)
  - `plugins::SUBSCRIBABLE` containing `"final_grade.published"`

- [ ] **Step 1: Write failing tests in `access/src/tests.rs` and `plugins/src/tests.rs`**

Assert `"final_grades:read"` parses to `Scope::FinalGradesRead`, appears in `Scope::ALL`, and `"final_grade.published"` is present in `plugins::SUBSCRIBABLE`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access -p plugins`
Expected: FAIL.

- [ ] **Step 3: Add `Scope::FinalGradesRead` and update `plugins::SUBSCRIBABLE`**

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p access -p plugins`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/access backend/crates/plugins/src/model.rs backend/crates/plugins/src/tests.rs
git commit -m "feat(access,plugins): add final_grades:read scope and final_grade.published event (ADR-0100)"
```

---

### Task 2: `learning::plugin_read::course_final_grades`, `api_types::PluginFinalGrade`, and `GET /plugin-api/courses/{id}/final-grades`

**Files:**
- Modify: `backend/crates/api-types/src/lib.rs` (add `PluginFinalGrade`)
- Modify: `backend/crates/learning/flows/src/plugin_read/{model.rs,repo.rs,service.rs}` (add `PluginFinalGrade` and `course_final_grades`)
- Modify: `backend/crates/plugins/src/routes/reads.rs` (add `get_course_final_grades` route at `/plugin-api/courses/{id}/final-grades`)
- Test: `backend/crates/learning/flows/src/plugin_read/tests.rs`

**Interfaces:**
- Consumes: `access::{Scope::FinalGradesRead, authorize_plugin_course}`, `final_grades.published_final_grades` (declared view) + `final_grades::list_period_titles` (or declared view for `final_grades.periods` — note: check `architecture.rs`: `learning` is layer 12 > `final_grades` layer 11, so either declare `final_grades.period_list` view in `0061` and `DECLARED_VIEWS` OR call a public helper `final_grades::published_for_plugin(conn, course_id, updated_since, cursor, limit)`! Using a public helper in `final_grades` is cleanest and matches `gradebook` / `assessment`!).
- Produces:
  - `api_types::PluginFinalGrade { pub period_id: Uuid, pub period_title: String, pub student_id: Uuid, pub score: Option<String>, pub status: Option<FinalStatusDto>, pub comment: Option<String>, pub published_at: DateTime<Utc> }`
  - `learning::plugin_read::course_final_grades(conn: &mut PgConnection, caller: &PluginCaller, course_id: Uuid, query: PluginListQuery) -> Result<PluginList<PluginFinalGrade>, PluginReadError>`
  - Route `GET /plugin-api/courses/{id}/final-grades` returning `Reply<Page<PluginFinalGrade>>` with `Cache-Control: no-store`.

- [ ] **Step 1: Write failing tests in `learning/flows/src/plugin_read/tests.rs`**

Verify:
- Unpublished draft final grades are excluded (Review Focus #3).
- `updated_since` and cursor pagination over `(published_at, period_id, student_id)` return exact pages without gaps or duplicates (Review Focus #4).
- `404` when `course_id` does not exist; `403` when outside `CourseScope` or missing `FinalGradesRead`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p learning plugin_read`
Expected: FAIL.

- [ ] **Step 3: Implement `final_grades::published_for_plugin`, `api_types::PluginFinalGrade`, `learning::plugin_read::course_final_grades`, and `plugins::routes::reads::get_course_final_grades`**

Follow the exact `authorize_plugin_course` order (`404` for unknown course, `403` for missing scope or ungranted course) established in `plugin_read/service.rs`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p final-grades -p learning -p plugins`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/api-types backend/crates/learning/final_grades backend/crates/learning/flows/src/plugin_read backend/crates/plugins/src/routes/reads.rs
git commit -m "feat(plugins,learning): add GET /plugin-api/courses/{id}/final-grades endpoint (ADR-0100)"
```

---

### Task 3: Server integration tests (`plugin_events.rs`, `authorization.rs`), OpenAPI export, and `vumlo-plugins` handoff check

**Files:**
- Modify: `backend/crates/server/tests/plugin_events.rs` (test `final_grade.published` delivery, course-grant scoping, retraction emitting no event, and `GET /plugin-api/courses/{id}/final-grades`)
- Modify: `backend/crates/server/tests/authorization.rs` (register `GET /plugin-api/courses/{id}/final-grades`)
- Modify: `backend/.sqlx/*`
- Modify: `web/openapi.json`

- [ ] **Step 1: Write failing tests in `server/tests/plugin_events.rs` and `authorization.rs`**

Cover Review Focus #1–#5 end-to-end through HTTP router and outbox delivery worker.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p server --test plugin_events --test authorization`
Expected: FAIL.

- [ ] **Step 3: Fix any issues, regenerate `.sqlx` and `web/openapi.json`**

Export `web/openapi.json` from the running/test OpenAPI spec (matching `server/src/app.rs` `/api/v1/openapi.json`) and run `CARGO_BUILD_JOBS=2 cargo sqlx prepare --workspace --all-features -- --all-targets`.

- [ ] **Step 4: Run Stage 3 verification gate**

Run (one at a time with `CARGO_BUILD_JOBS=2`):
- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo sqlx prepare --workspace --check -- --all-targets`
- `SQLX_OFFLINE=true cargo check --workspace --all-targets --all-features`
- `cargo test -p plugins --no-run`
- `cargo test -p server --test architecture --test authorization --test plugin_events`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/server backend/.sqlx web/openapi.json
git commit -m "test(server): verify final_grade.published events, final_grades:read scope, and OpenAPI (ADR-0100)"
```

> **Follow-up in `vumlo-plugins` (separate repository PR, after Stage 3 merges):**
> - Update `vumlo_plugins/testing/openapi_plugin_api.json` from `web/openapi.json`.
> - Add `"final_grade.published"` to `vumlo_plugins/manifest.py` `SUBSCRIBABLE`, and `"final_grades:read"` to `SCOPES`.
> - Add `PluginClient.course_final_grades(course_id, *, cursor=None, limit=..., updated_since=None)` to `vumlo_plugins/client.py` and matching `FakeCore` support in `vumlo_plugins/testing/fakecore.py`.
> - Update `tests/test_manifest.py`, `tests/test_client.py`, and `tests/test_fake_core_contract.py` and run `uv run pytest`.
