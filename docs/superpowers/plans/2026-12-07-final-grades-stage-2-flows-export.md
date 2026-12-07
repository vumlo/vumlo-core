# Final Grades Stage 2: Course Lifecycle Flows and Combined XLSX Export Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Wire `final_grades` into course lifecycle flows (university auto-`"Final"` period on `POST /courses`, course delete guard/purge, template period copy) and append published final-grade columns to `GET /courses/{id}/gradebook/export.xlsx`.

**Architecture:** Move `POST /courses` from `teaching` to `learning::courses` (`flows`) so regular course creation initializes a `"Final"` period in `InstitutionMode::University` inside the same transaction. Wire `final_grades` into `learning::courses::{delete, make_template, create_from_template}`. Refactor `gradebook::export` into a snapshot + pure table/workbook builder with optional extra final-grade columns, and move `GET /courses/{id}/gradebook/export.xlsx` to `learning::courses` so both `gradebook` and `final_grades::published_for_export` read inside one `REPEATABLE READ, READ ONLY` transaction.

**Tech Stack:** Rust 2024, Axum, SQLx, `rust_xlsxwriter`, `utoipa`.

**Spec:** `docs/superpowers/specs/2026-12-07-final-grades-design.md` (ADR-0100, Stage 2 of 4; branch `feat/final-grades-flows-export` stacked on `feat/final-grades-core`).

## Global Constraints

- Exact existing URLs, HTTP statuses, and response headers must be preserved (`POST /api/v1/courses`, `GET /api/v1/courses/{id}/gradebook/export.xlsx` with `Cache-Control: private, no-store` and `Content-Disposition`).
- Never mutate on `GET`: university default `"Final"` period is created only in `learning::courses::create` (and `create_from_template` when template had 0 periods).
- XLSX export reads **published** final grades only (`published_score` / `published_status`), never `draft_*` values, and writes status strings as text (never formulas).
- `gradebook` remains strictly below `final_grades` (no `gradebook -> final_grades` dependency).
- Verification runs use `CARGO_BUILD_JOBS=2`, `--workspace --all-targets --all-features`, `sqlx prepare --check`, `architecture`, and `authorization`.

## Review Focus

1. **Creating a regular course in `university` mode automatically creates `"Final"` (`whole_course`), while `school` mode creates 0 periods and templates never auto-create `"Final"`:** Deleting `"Final"` afterwards keeps it deleted (pinned in Task 1 & Task 3).
2. **Deleting a course with final grades returns `409 Conflict` (`CourseHasFinalGrades`), and deleting a course with only empty periods purges them cleanly:** Prevents silent data loss on graded courses (pinned in Task 1 & Task 3).
3. **Making a template and creating a course from it preserves period structure, module mappings, and parent/child rollup links:** Newly created module IDs and period IDs are remapped accurately (pinned in Task 1 & Task 3).
4. **XLSX export includes published final-grade columns before `Note` and NEVER includes draft final grades:** Status values (`Not attested`, `Exempt`, `Passed`, `Failed`) are written safely as plain text strings (pinned in Task 2 & Task 3).
5. **Combined XLSX export runs in one `REPEATABLE READ, READ ONLY` transaction:** Prevents snapshot skew between assignment marks and final grades (pinned in Task 2 & Task 3).

---

### Task 1: Move `POST /courses` to `learning::courses` and wire lifecycle delete + template hooks

**Files:**
- Modify: `backend/crates/learning/flows/Cargo.toml` (add `final-grades.workspace = true`)
- Modify: `backend/crates/learning/flows/src/error.rs` (add `LearningError::FinalGrades(#[from] FinalGradesError)` and `CourseHasFinalGrades` -> `409 Conflict`)
- Modify: `backend/crates/learning/flows/src/state.rs` (carry `pub grading_scale: GradingScale` / `pub mode: InstitutionMode` if not already carried — inspect `LearningState` and add `mode: InstitutionMode`)
- Modify: `backend/crates/learning/flows/src/courses/routes.rs` & `routes/lifecycle.rs` (mount `POST /courses` moved from `teaching`)
- Modify: `backend/crates/learning/flows/src/courses/service/lifecycle.rs` (add `create`; update `delete`, `make_template`, `create_from_template`)
- Modify: `backend/crates/learning/teaching/src/routes/mod.rs` (remove `create_course` route so `learning` owns `POST /courses` without duplicate Axum/OpenAPI registration)
- Modify: `backend/crates/server/src/app.rs` (pass `InstitutionMode` into `LearningState`)
- Test: `backend/crates/learning/flows/src/tests.rs`

**Interfaces:**
- Consumes: `teaching::create_course`, `final_grades::{init_default_period, copy_periods, has_final_grades_in_course, purge_course}`
- Produces:
  - `learning::courses::create(conn: &mut PgConnection, actor: &Actor, mode: InstitutionMode, title: CourseTitle, term_id: Option<Uuid>, unit_id: Option<Uuid>) -> Result<Course, LearningError>`
  - `LearningError::CourseHasFinalGrades` (`409 Conflict`)

- [ ] **Step 1: Write failing tests in `learning/flows/src/tests.rs`**

Test:
- `courses::create` in `InstitutionMode::University` creates `"Final"` (`whole_course`); in `InstitutionMode::School` creates 0 periods (Review Focus #1).
- `courses::delete` returns `Err(LearningError::CourseHasFinalGrades)` when any final grade exists, and succeeds + deletes empty periods otherwise (Review Focus #2).
- `courses::make_template` + `courses::create_from_template` remaps `Modules` and `Periods` rollup references to the copied course's new module/period IDs (Review Focus #3).

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p learning`
Expected: FAIL.

- [ ] **Step 3: Move `POST /courses` route to `learning::courses`, update `LearningState`, `lifecycle.rs`, and `server/src/app.rs`**

Verify `teaching::create_course` stays `pub` on `teaching` for `learning::courses::create` (and any existing tests) to call inside the transaction.

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p teaching -p learning`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/learning backend/crates/server/src/app.rs
git commit -m "feat(learning): wire final_grades into course creation, templates, and delete guard (ADR-0100)"
```

---

### Task 2: Refactor `gradebook::export` and move `GET /courses/{id}/gradebook/export.xlsx` to `learning`

**Files:**
- Modify: `backend/crates/learning/gradebook/src/export.rs` & `export/tests.rs` (`FinalExportColumn`, `FinalExportValue`, `table_with_finals`)
- Modify: `backend/crates/learning/gradebook/src/service.rs`, `routes.rs`, `lib.rs` (expose `export_snapshot(conn, actor, with_totals, course_id)` and `export::workbook`; remove `export_gradebook` route from `gradebook/src/routes.rs`)
- Modify: `backend/crates/learning/flows/src/courses/routes/lifecycle.rs` (or new `routes/export.rs` + `courses/routes.rs`, `courses/service/export.rs`) to serve `GET /courses/{id}/gradebook/export.xlsx`
- Test: `backend/crates/learning/gradebook/src/export/tests.rs`

**Interfaces:**
- Consumes: `gradebook::{export_snapshot, workbook}`, `final_grades::published_for_export`
- Produces:
  - `gradebook::export::FinalColumn { pub title: String }`
  - `gradebook::export::FinalCell { pub score: Option<Decimal>, pub status: Option<String> }`
  - `gradebook::export_workbook(title_and_snapshot, finals) -> Result<Vec<u8>, GradebookError>`
  - Route `GET /courses/{id}/gradebook/export.xlsx` in `learning::courses`

- [ ] **Step 1: Write failing unit tests in `gradebook/src/export/tests.rs`**

Verify:
- `table_with_finals` appends one column per final-grade period immediately before `"Note"`, writes numeric scores as `Value::Number`, status labels as `Value::Text`, and blanks as `Value::Blank` (Review Focus #4).
- With 0 final-grade periods, output matches existing `table` header/rows identically.

- [ ] **Step 2: Run test to verify it fails**

Run: `CARGO_BUILD_JOBS=2 cargo test -p gradebook`
Expected: FAIL.

- [ ] **Step 3: Implement `table_with_finals` / `export_snapshot` in `gradebook` and mount `GET /courses/{id}/gradebook/export.xlsx` in `learning::courses`**

Ensure the handler in `learning` opens a transaction with `SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY`, calls `gradebook::export_snapshot` first (authorizing `ViewGradebook`), then `final_grades::published_for_export`, then builds the workbook with the exact `Content-Type`, `Content-Disposition`, and `Cache-Control: private, no-store` headers (Review Focus #5).

- [ ] **Step 4: Run crate tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p gradebook -p learning`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/learning/gradebook backend/crates/learning/flows
git commit -m "feat(gradebook,learning): append published final grades to gradebook XLSX export (ADR-0100)"
```

---

### Task 3: Server integration tests & Stage 2 verification gate

**Files:**
- Modify: `backend/crates/server/tests/final_grades.rs` (HTTP tests for university `POST /courses` auto-period, school empty course, delete `409`, template period remapping, and `GET /courses/{id}/gradebook/export.xlsx` workbook contents verifying draft non-leakage)
- Modify: `backend/crates/server/tests/gradebook.rs` (verify any existing export tests still pass unchanged)
- Modify: `backend/.sqlx/*`

- [ ] **Step 1: Add HTTP integration tests in `server/tests/final_grades.rs`**

Parse the downloaded XLSX bytes (or verify via `calamine` / zip XML inspection if already in dev-deps, else inspect `xl/sharedStrings.xml` and `xl/worksheets/sheet1.xml` via std/existing zip dev-dep — check `backend/Cargo.toml` before adding anything; never add an unlisted crate without ADR-0014!) to assert published final grade appears and draft final grade does NOT appear in the workbook (Review Focus #4).

- [ ] **Step 2: Run targeted tests**

Run: `CARGO_BUILD_JOBS=2 cargo test -p server --test final_grades --test gradebook --test courses --test authorization --test architecture`
Expected: PASS (after fixing any minor issues and running `cargo sqlx prepare --workspace --all-features -- --all-targets`).

- [ ] **Step 3: Run Stage 2 verification gate**

Run (one at a time with `CARGO_BUILD_JOBS=2`):
- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo sqlx prepare --workspace --check -- --all-targets`
- `SQLX_OFFLINE=true cargo check --workspace --all-targets --all-features`
Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add backend/crates/server backend/.sqlx
git commit -m "test(server): verify course lifecycle, templates, and final-grade XLSX export (ADR-0100)"
```
