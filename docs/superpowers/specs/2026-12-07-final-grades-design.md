# Final grades: course periods, system suggestions, and published records

Status: accepted by the owner on 2026-12-07 (ADR-0100), not built. Roadmap item 5 (first module), stacked on `release/0.8.0` (ADR-0099).

## 1. Intent

ADR-0031 recorded the direction for final grades (`institution.mode` selects the default scale and shapes final-grade calculation: *the teacher enters the final grade, and the system computes and suggests a value, from the marks at a school and from the sum of points at a university*), leaving periods, computation, rounding, and storage to a dedicated ADR. ADR-0089 built the `hundred`-scale course layout and totals while leaving `twelve` without course totals.

Deliver a complete vertical slice for final grades:

1. **Course-scoped grading periods.** University courses default to a single `whole_course` `"Final"` period automatically on creation; school courses start empty with one-click presets (`school_year`: Semester 1 + Semester 2 + Year; `single_final`: Final) and custom period authoring (`whole_course`, `modules`, `periods` rollup).
2. **Teacher-entered values with special statuses.** Each `(period, student)` cell holds either a numeric grade (`1..=12` integer on `twelve`; `0..=target` up to 2 decimals on `hundred`) or a non-numeric status (`not_attested`, `exempt`, `passed`, `failed`), plus an optional plain-text comment, with separate draft and published slots and an immutable `grade_history` log.
3. **Pure, deterministic suggestions.** Suggestions always read **published** marks (or published child-period final grades for rollups), round half-up to an integer (`MidpointAwayFromZero`) on both scales while exposing the exact unrounded value and any unpublished-draft counts alongside, and let teachers review and apply them with explicit choice over overwriting existing drafts.
4. **Integrated staff, student, export, and plugin surfaces.** Teachers manage periods and final grades in a new `"Final grades"` mode inside `/course/grades`, students see published final grades on `/course/grades` and `/grades`, `gradebook/export.xlsx` appends published final-grade columns, and plugins gain `final_grades:read` + `final_grade.published` (additive to `api = "2"`).

### Goals

- Honor ADR-0031: the system suggests, the teacher decides and publishes; no auto-published final grades.
- Enforce Vumlo's visibility invariants (CLAUDE.md §6): students, plugins, and XLSX exports see published final grades only and never draft values.
- Maintain strict layer boundaries: `final_grades` sits at layer 11 as a sibling of `progress`, reading lower layers only through declared views or public service helpers, and never modifying `gradebook` or `progress` tables directly.
- Keep period calculation deterministic even when assignments lack `due_at` or `class_on` dates (`whole_course`, `modules`, `periods` rollup).

### Non-goals

- Institution-wide grading periods under `org.terms` or central term lockouts in `web-admin`.
- Automatic ECTS/letter grade conversion tables (special statuses cover `not_attested`, `exempt`, `passed`, `failed`).
- Per-period locking after publish (final grades remain editable with full `grade_history` until course archival; `AccessError::Archived` freezes all writes).
- `vumlo-plugins` Python SDK updates inside `vumlo-core` (tracked as a follow-up PR in `vumlo-plugins`).
- Cross-course group/student transcript report cards in `web-admin` (can build on `final_grades.published_final_grades` later).

### Anti-goals

- Reading draft assignment scores or unpublished draft final grades in suggestions, student endpoints, plugin reads, or XLSX exports.
- Mutating the database during `GET` requests (e.g., lazily inserting `"Final"` on `GET` instead of creating it in `learning::courses::create` and backfilling in migration `0061`).
- Allowing `periods` rollups to chain arbitrarily deep or form cycles.
- Letting `CourseRole::Assistant` modify final grades or periods (assistants view read-only; owner, teachers, admins, and unit grants with `UnitAbility::Grade` manage and publish).

---

## 2. Approaches

### Crate placement (`final_grades` at layer 11, sibling of `progress`)

- **Approach A (chosen):** Create `backend/crates/learning/final_grades` (package `final-grades`, schema `final_grades`) at layer 11 as a sibling of `progress` (`teaching < content < assessment < gradebook < {progress, final_grades} < learning`). `final_grades` depends on `gradebook`, `content`, `teaching`, `org`, `events`, `access`, `api-types`, `common`, and `vumlo-config`, but neither `progress` nor `final_grades` depends on the other. Cross-crate flows (course creation auto-period, template copy, course delete guard/purge, and combined XLSX export) live in `learning` (`flows`).
- **Approach B (rejected):** Put final grades inside `gradebook` or as an optional `module-api` module. Putting them in `gradebook` swells an already large crate and couples period schemas/history to assignment grading; making them an optional `module-api` module complicates integration with core `gradebook/export.xlsx`, `/grades`, `learning::courses`, and `institution.mode` defaults (ADR-0031).

### Period scoping (`whole_course`, `modules`, `periods` rollup)

- **Approach A (chosen):** Three explicit source kinds: `whole_course`, `modules` (referencing top-level `content.modules` with `parent_id IS NULL`), and `periods` (referencing child `whole_course`/`modules` periods of the same course, max depth 1). Works reliably whether or not assignments have `due_at` / `class_on` dates, and maps naturally onto `gradebook::layout`'s `course` (top-level module) structure.
- **Approach B (rejected):** Date-range filtering on `due_at`/`class_on` or sub-periods under `org.terms`. Many assignments and `no_submission` grades lack dates, and courses across faculties/classes vary in whether they use semesters, trimesters, or single-term finals.

### Final grade values & lifecycle

- **Approach A (chosen):** Mutually exclusive numeric `score` (`1..=12` int on `twelve`, `0..=target` 2dp on `hundred`) or `status` (`not_attested`, `exempt`, `passed`, `failed`), plus optional `comment` (`<= 4000` chars). Draft/publish slots + immutable `final_grades.grade_history`, editable until course archival (`AccessError::Archived`).
- **Approach B (rejected):** Per-period lock flags or numeric-only values. Per-period lock/unlock workflows add friction for teacher typo corrections that `grade_history` already audits safely; numeric-only values cannot express `н/а`, `звільнено`, or pass/fail outcomes.

### Suggestion rounding

- **Approach A (chosen):** Half-up integer (`Decimal::round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero)`) on both `twelve` (`1..=12`) and `hundred` (`0..=target`), while always returning `raw_suggested` (2dp) and `unpublished_drafts` beside `suggested_score`. Teachers can still manually enter up to 2 decimal places on `hundred`.
- **Approach B (rejected):** Exact 2dp suggestion on `hundred` or configurable per-period rounding modes. Final course grades in journals/transcripts are almost universally whole numbers, while keeping manual 2dp entry available covers exceptions without extra per-period settings UI.

---

## 3. Architecture & Layering (`final_grades`, layer 11)

### Crate dependencies and `architecture.rs`

`backend/crates/learning/final_grades/Cargo.toml`:
- Allowed dependencies: `common`, `access`, `events`, `vumlo-config`, `org`, `teaching`, `content`, `gradebook`, `api-types`, `axum`, `chrono`, `rust_decimal`, `serde_json`, `sqlx`, `thiserror`, `utoipa`, `utoipa-axum`, `uuid`.
- Must NOT depend on `assessment`, `progress`, `learning`, `plugins`, or `server`.

`backend/crates/server/tests/architecture.rs`:
- Add `Unit { name: "final_grades", dir: "learning/final_grades/src", schema: Some("final_grades"), layer: 11 }`.
- Tighten `a_unit_reads_its_own_layer_and_the_declared_views_below_it`: a unit may read a schema's raw tables **only when `Some(schema) == unit.schema`** (or when `unit.schema.is_none()` and `layer == unit.layer`, e.g., `activity` has no schema). Two schema-owning crates at layer 11 (`progress` and `final_grades`) cannot read each other's raw tables!
- Add `"final_grades.published_final_grades"` to `DECLARED_VIEWS`.
- Keep `MODULES = &["teaching", "content", "assessment", "gradebook", "progress"]` (or add `"final_grades"` only with a sibling rule ensuring neither `progress` nor `final_grades` lists the other or `learning`, while neither lists any crate above `gradebook`). Specifically: test that `progress` and `final_grades` list only crates below layer 11 (not each other, and not `learning`).

### Cross-layer reads & `gradebook` public helpers

`final_grades` reads lower layers **strictly through declared views** (`auth.people`, `org.term_list`, `teaching.course_list`, `teaching.effective_members`, `content.module_list`, `content.item_list`, `content.assignment_list`, `gradebook.published_grades`) **plus** public service functions on `gradebook` (passing `&mut PgConnection`):

1. `gradebook::course_target(conn: &mut PgConnection, scale: GradingScale, course_id: Uuid) -> Result<Option<Decimal>, GradebookError>`
   - Returns `Some(settings.target)` on `GradingScale::Hundred`, `None` on `Twelve`.
2. `gradebook::period_suggestion_inputs(conn: &mut PgConnection, scale: GradingScale, course_id: Uuid) -> Result<PeriodSuggestionInputs, GradebookError>`
   - Reads `gradebook.course_settings`, `gradebook.groups`, `gradebook.group_items`, `gradebook.grades` (only inside `gradebook`!), `content.module_list`, `content.item_list`, `content.assignment_list`, and `teaching.effective_members` in one helper.
   - Returns structured inputs for `final_grades::suggest`:
     - `settings: gradebook::Settings` (`target`, `pass_mark`, `layout`)
     - `groups: Vec<gradebook::GroupDef>`
     - `assignments: Vec<SuggestionAssignment>` (`assignment_id`, `top_module_id`, `group_key`, `max_points`, `is_bonus`) — visible published assignments only (`course`, `module`, `parent`, `item` published with `publish_at <= now()`).
     - `published_scores: HashMap<(Uuid, Uuid), Decimal>` — published assignment scores only (`gradebook.published_grades` semantics).
     - `unpublished_draft_assignments: HashMap<Uuid, Vec<Uuid>>` — per `student_id`, list of `assignment_id`s in visible published assignments that have `has_unpublished_changes` (non-null `draft_score IS DISTINCT FROM published_score` or draft feedback/score pending). Note: draft *values* are NEVER returned to `final_grades`, only which `(student_id, assignment_id)` pairs have unpublished draft changes so `final_grades` can count `unpublished_drafts` per period!
3. Refactor `gradebook::export` (Stage 2):
   - Expose `pub struct ExportColumn` / `pub fn workbook_with_finals(...)` (or extend `gradebook::export::table` + `gradebook::service::export_snapshot`) so `learning` (`flows`) runs `GET /courses/{id}/gradebook/export.xlsx` in a single `REPEATABLE READ, READ ONLY` transaction, fetching `gradebook` data + `final_grades::published_for_export`, appending published final-grade columns before `Note`.

---

## 4. Periods, Defaults, Presets, and Templates

### Period model (`final_grades.periods`)

Each period belongs to one course (`course_id`):
- `id: Uuid` (UUID v7)
- `course_id: Uuid` (`REFERENCES teaching.courses (id) ON DELETE CASCADE`)
- `title: String` (trimmed, 1..=100 chars, no control chars)
- `position: i32` (`>= 0`, ordered ascending then `id`)
- `source: PeriodSource`:
  - `WholeCourse` (`"whole_course"`): aggregates all visible published assignments in the course.
  - `Modules` (`"modules"`): aggregates visible published assignments whose **top-level ancestor module** (`parent_id IS NULL`) is listed in `final_grades.period_modules`. Validation: `module_ids` must be non-empty (`>= 1` distinct ID), every `module_id` must belong to `course_id` and be a top-level module (`parent_id IS NULL` in `content.module_list`); `source_period_ids` must be empty.
  - `Periods` (`"periods"`): rolls up published numeric final grades of child periods listed in `final_grades.period_sources`. Validation: `source_period_ids` must be non-empty (`>= 1` distinct ID), every `source_period_id` must belong to `course_id`, cannot equal `period_id`, and **must itself have `source` in `('whole_course', 'modules')`** (max depth 1, cycles impossible). `module_ids` must be empty.

Additional validation on `PATCH /final-grades/periods/{period_id}`:
- Changing a period's `source` from `whole_course` or `modules` to `periods` is refused with `409 Conflict` if another period already references it as a `source_period_id` (would violate max depth 1).
- Reordering periods (`PUT /courses/{id}/final-grades/periods/order` or `position` in `PATCH`): updates `position` cleanly in one transaction; must list all existing period IDs of the course if using the reorder endpoint (`422` otherwise).

### Initialization by `institution.mode` & Presets

1. **`InstitutionMode::University` default:**
   - Creating a regular course (`POST /courses` moved to `learning::courses::create`, wrapping `teaching::create_course`) inserts one period `{ title: "Final", position: 0, source: "whole_course" }` in the same transaction. Draft templates do NOT need a default period until turned into a course (or if copied from a template with periods, keep the template's periods; if `create_from_template` runs in `university` mode on a template that has 0 periods, it inserts `"Final"`).
   - Migration `0061_final_grades.sql` backfills `"Final"` (`whole_course`, `position = 0`) for every existing `teaching.courses` row where `kind = 'regular'` and `org.installation.mode = 'university'` (if `org.installation` already exists with `'university'`).
   - If a teacher deletes that `"Final"` period, it stays deleted (`GET` never recreates it).
2. **`InstitutionMode::School` & Presets:**
   - New regular courses start with `0` periods.
   - `POST /courses/{id}/final-grades/periods/preset`:
     - Body: `{ "preset": "school_year" | "single_final" }`.
     - Allowed only when the course currently has **0 periods** (`409 Conflict` if `periods.len() > 0`).
     - `school_year`: creates 3 periods in one transaction:
       1. `"Semester 1"` (`position = 0`, `source = "modules"`, initially empty? Wait — `Modules` validation requires `>= 1` module OR wait: on a brand new preset before modules are assigned, should `school_year` preset allow `module_ids = []` or bind existing modules? Let's define this cleanly!).
       - **Important edge-case rule:** When `POST .../preset` creates `"Semester 1"` and `"Semester 2"` with `source = "modules"` on a course that may not have top-level modules yet (or may have 1+ top-level modules), allow `module_ids` to be empty (`0` modules mapped) on `Modules` periods — when `module_ids` is empty, `suggest` cleanly yields `suggested_score = None` (`no_sources`), and teachers pick the modules in Period Settings before expecting suggestions! Requiring `>= 1` module on `POST/PATCH` of an explicit `Modules` period only if desired, OR allowing empty `module_ids` on `Modules` periods consistently (so deleting a module via `ON DELETE CASCADE` on `period_modules` never corrupts a period!) is much safer and avoids a dangling invalid state when a module is deleted!
       - Let's make that an explicit invariant: **`Modules` periods allow 0 or more mapped top-level modules** (empty = no sources yet, `suggested_score = None`), so `content.modules` deletion (`ON DELETE CASCADE` on `period_modules`) never breaks period validity. Only `Periods` rollups require `>= 1` `source_period_id` (guarded by `ON DELETE RESTRICT` + delete `409` guard).
       2. `"Semester 2"` (`position = 1`, `source = "modules"`, `module_ids = []`).
       3. `"Year"` (`position = 2`, `source = "periods"`, `source_period_ids = [sem1.id, sem2.id]`).
     - `single_final`: creates `"Final"` (`position = 0`, `source = "whole_course"`).

### Delete & Template Lifecycle Guards

- `DELETE /final-grades/periods/{period_id}`:
  - Refuses with `409 Conflict` if `final_grades.grades` has any row for `period_id` (draft or published).
  - Refuses with `409 Conflict` if `final_grades.period_sources` references `period_id` as a `source_period_id`.
- `learning::courses::delete`:
  - Checks `final_grades::has_final_grades_in_course(conn, course_id)` right alongside `gradebook::has_grades_in_course` and `assessment::has_submitted_in_course`; returns `409 Conflict` (`CourseHasFinalGrades`) if any grade exists.
  - Calls `final_grades::purge_course(conn, course_id)` (deletes periods, cascading `period_modules` and `period_sources`) before `teaching::finish_delete_course`.
- `learning::courses::{make_template, create_from_template}`:
  - Calls `final_grades::copy_periods(conn, from_id, to_id, &module_id_map)` after `content::copy_course_content`, remapping `period_id`, `period_modules.module_id`, and `period_sources.source_period_id`.
  - In `create_from_template`, if `mode == InstitutionMode::University` and `to_id` ended up with 0 periods, creates `"Final"`.

---

## 5. Final Grade Values, Suggestions, and Publishing

### Value model (`final_grades/src/model.rs`)

A cell value is represented by:
- `score: Option<Decimal>`
- `status: Option<FinalStatus>` where `FinalStatus` is:
  - `NotAttested` (`"not_attested"`)
  - `Exempt` (`"exempt"`)
  - `Passed` (`"passed"`)
  - `Failed` (`"failed"`)
- `comment: Option<String>` (trimmed plain text, `1..=4000` chars, `\n`/`\r`/`\t` allowed, other control chars forbidden; blank trims to `None`).

Mutual-exclusivity & scale rules:
1. `score` and `status` cannot both be `Some(...)` (`422` on `status`).
2. `GradingScale::Twelve`: if `score` is `Some(v)`, `v` must be an integer (`v.fract().is_zero()`) in `1..=12` (`422` on `score`). Note: `0` is NOT valid on the Ukrainian 12-point scale (unattested students use `status = "not_attested"`).
3. `GradingScale::Hundred`: if `score` is `Some(v)`, `v` must satisfy `0 <= v <= target` (`target` from `gradebook.course_settings`, default `100`) with scale `<= 2` (`422` on `score`).
4. Clearing a cell: sending `score: null, status: null, comment: null` clears all draft fields (`NULL`). A comment alone (`score: null, status: null, comment: "..."`) is rejected with `422` on `comment` unless either `score` or `status` is set (matching `gradebook` where feedback without a score/status isn't a standalone grade — wait: `gradebook` actually allows comment-only? Let's check: allowing optional comment with score/status, and rejecting comment-only OR allowing comment-only? Keeping it consistent: require `score` or `status` when `comment` is non-empty, or allow clearing everything to `null` — clean and unambiguous).

### Suggestion engine (`final_grades/src/suggest.rs` — pure, zero SQL)

For a given `(period, student)`:
1. **Input collection (published only):**
   - `WholeCourse`: all visible published assignments in the course.
   - `Modules`: visible published assignments whose `top_module_id` is in `period.module_ids`.
   - `Periods`: child periods in `period.source_period_ids`, reading each child period's **published** final grade (`published_score` / `published_status`).
2. **Unpublished drafts count (`unpublished_drafts: u32`):**
   - For `WholeCourse` / `Modules`: count of assignments in scope where `(student_id, assignment_id)` has `has_unpublished_changes` in `gradebook`.
   - For `Periods`: count of child periods in `source_period_ids` where `final_grades.grades` for `(child_period_id, student_id)` has unpublished draft changes (`draft_score IS DISTINCT FROM published_score OR draft_status IS DISTINCT FROM published_status OR draft_comment IS DISTINCT FROM published_comment`).
3. **Computation (`GradingScale::Hundred`):**
   - `WholeCourse`: `gradebook::layout::compute(&settings, &defs, &all_entries)` -> `raw = outcome.total`, `suggested = round_half_up_int(raw).min(settings.target)`, `passed = outcome.passed`.
   - `Modules`: `gradebook::layout::compute(&settings, &scoped_defs, &scoped_entries)`:
     - Note: in `custom` layout, filter `defs` to groups that actually have at least one assignment in `scoped_entries` (already how `layout::compute` handles empty groups), and in `course` layout, filter `defs` to modules in `period.module_ids`. Notice `settings.target` still caps the period total if a module subset exceeds `target`. If `scoped_entries.is_empty()`, `raw = None, suggested = None`.
   - `Periods`: iterate over child periods in `source_period_ids`:
     - If child's `published_status == Some(FinalStatus::Exempt)`: skip child (exempt from that period).
     - Else if child's `published_score == Some(s)`: include `s`.
     - Else (child has no published grade, or `not_attested` / `passed` / `failed`): record as missing source (`missing_sources += 1`).
     - If `missing_sources > 0` or `included.is_empty()`: `raw = None, suggested = None`.
     - Else: `raw = (sum / len).round_dp_with_strategy(2, MidpointAwayFromZero)`, `suggested = round_half_up_int(raw).min(target)`.
4. **Computation (`GradingScale::Twelve`):**
   - `WholeCourse` / `Modules`: collect non-null `published_score` values across assignments in scope (ungraded/empty assignments are ignored, matching Ukrainian school journal averaging). If none -> `raw = None, suggested = None`. Else `raw = (sum / count).round_dp_with_strategy(2, MidpointAwayFromZero)`, `suggested = round_half_up_int(raw).clamp(1, 12)`.
   - `Periods`: same rollup rule as above (skip `Exempt`, require all non-exempt children to have `published_score`), clamped to `1..=12`.

### Drafts, Apply Suggested, Publish, and History

- **Roster rules:** Only active students on `teaching.effective_members` (`role = 'student'`) can be written to (draft save, apply suggested, or publish). Former students (those who left the course or were excluded, ADR-0037) keep existing `final_grades.grades` rows as **read-only** on the staff board and can still view their own published final grades via `ViewFormerFinalGrades`.
- **Save draft (`PUT /courses/{id}/final-grades/periods/{period_id}/students/{student_id}`):**
  - Authorizes `ManageFinalGrades`.
  - Validates score/status/comment against scale and course target.
  - Upserts `final_grades.grades` (`draft_*` columns, preserving `published_*` untouched).
  - Appends a `'save_draft'` row to `final_grades.grade_history`.
  - Calls `events::audit_implicit` if admin or unit-grant access.
- **Apply suggested (`POST /courses/{id}/final-grades/periods/{period_id}/apply-suggested`):**
  - Body: `{ "student_ids"?: Uuid[], "overwrite": bool }` (defaults: all active students, `overwrite: false`).
  - Computes suggestions from current published marks; for each targeted active student where `suggested_score.is_some()` and (`overwrite` OR existing draft `score.is_none() && status.is_none()`):
    - Sets `draft_score = suggested_score`, `draft_status = NULL`, preserving `draft_comment` (or setting `draft_comment` unchanged).
    - Appends `'apply_suggested'` row to `final_grades.grade_history`.
  - Returns `{ applied_count, skipped_count }`.
- **Publish (`POST /courses/{id}/final-grades/periods/{period_id}/publish`):**
  - Body: `{ "student_ids"?: Uuid[] }` (`None` = all active students in the course with unpublished changes in `period_id`).
  - Copies `draft_score -> published_score`, `draft_status -> published_status`, `draft_comment -> published_comment`, sets `published_at = now()` where `draft_*` differs from `published_*` (for active students only).
  - Appends `'publish'` row to `final_grades.grade_history` for each changed student.
  - Emits `Event::FinalGradePublished { course_id, period_id, student_id }` for each active student whose published final grade became non-empty (retraction to `(NULL, NULL, NULL)` emits nothing, matching ADR-0028).
  - Note: Publishing a `whole_course` or `modules` period makes those published final grades immediately available for a dependent `periods` rollup's suggestions.

---

## 6. Data Model (`backend/migrations/0061_final_grades.sql`)

```sql
CREATE SCHEMA final_grades;

CREATE TABLE final_grades.periods (
    id         uuid        PRIMARY KEY,
    course_id  uuid        NOT NULL REFERENCES teaching.courses (id) ON DELETE CASCADE,
    title      text        NOT NULL CHECK (title = btrim(title) AND char_length(title) BETWEEN 1 AND 100),
    position   integer     NOT NULL CHECK (position >= 0),
    source     text        NOT NULL CHECK (source IN ('whole_course', 'modules', 'periods')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX periods_course_idx ON final_grades.periods (course_id, position, id);

CREATE TABLE final_grades.period_modules (
    period_id uuid NOT NULL REFERENCES final_grades.periods (id) ON DELETE CASCADE,
    module_id uuid NOT NULL REFERENCES content.modules (id) ON DELETE CASCADE,
    PRIMARY KEY (period_id, module_id)
);

CREATE TABLE final_grades.period_sources (
    period_id        uuid NOT NULL REFERENCES final_grades.periods (id) ON DELETE CASCADE,
    source_period_id uuid NOT NULL REFERENCES final_grades.periods (id) ON DELETE RESTRICT,
    PRIMARY KEY (period_id, source_period_id),
    CHECK (period_id <> source_period_id)
);

CREATE TABLE final_grades.grades (
    period_id         uuid         NOT NULL REFERENCES final_grades.periods (id) ON DELETE CASCADE,
    student_id        uuid         NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
    draft_score       numeric(6,2),
    draft_status      text         CHECK (draft_status IN ('not_attested', 'exempt', 'passed', 'failed')),
    draft_comment     text         CHECK (draft_comment IS NULL OR (draft_comment = btrim(draft_comment) AND char_length(draft_comment) BETWEEN 1 AND 4000)),
    published_score   numeric(6,2),
    published_status  text         CHECK (published_status IN ('not_attested', 'exempt', 'passed', 'failed')),
    published_comment text         CHECK (published_comment IS NULL OR (published_comment = btrim(published_comment) AND char_length(published_comment) BETWEEN 1 AND 4000)),
    published_at      timestamptz,
    updated_at        timestamptz  NOT NULL DEFAULT now(),
    PRIMARY KEY (period_id, student_id),
    CHECK (NOT (draft_score IS NOT NULL AND draft_status IS NOT NULL)),
    CHECK (NOT (published_score IS NOT NULL AND published_status IS NOT NULL))
);
CREATE INDEX grades_student_idx ON final_grades.grades (student_id);

CREATE TABLE final_grades.grade_history (
    id         uuid         PRIMARY KEY,
    period_id  uuid         NOT NULL REFERENCES final_grades.periods (id) ON DELETE CASCADE,
    student_id uuid         NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
    action     text         NOT NULL CHECK (action IN ('save_draft', 'apply_suggested', 'publish')),
    score      numeric(6,2),
    status     text         CHECK (status IN ('not_attested', 'exempt', 'passed', 'failed')),
    comment    text,
    actor_id   uuid         REFERENCES auth.users (id) ON DELETE SET NULL,
    at         timestamptz  NOT NULL DEFAULT now(),
    CHECK (NOT (score IS NOT NULL AND status IS NOT NULL))
);
CREATE INDEX grade_history_lookup_idx ON final_grades.grade_history (period_id, student_id, at DESC, id DESC);

-- Declared view for layers above (learning / plugins): published values only, never draft_*.
CREATE VIEW final_grades.published_final_grades AS
SELECT period_id, student_id, published_score, published_status, published_comment, published_at
FROM final_grades.grades
WHERE published_at IS NOT NULL
   OR published_score IS NOT NULL
   OR published_status IS NOT NULL
   OR published_comment IS NOT NULL;
```

Backfill in `0061_final_grades.sql`:
- When `EXISTS (SELECT 1 FROM org.installation WHERE mode = 'university')`: insert one `"Final"` (`position = 0`, `source = 'whole_course'`) period with deterministic/generated `gen_random_uuid()` (or `md5`-derived v4/v7 uuid if extension unavailable — use `gen_random_uuid()`, built into PostgreSQL 13+, matching existing migrations) for each existing `teaching.courses` row with `kind = 'regular'` that has no rows in `final_grades.periods`.

---

## 7. Authorization, API, Export, and Plugin Protocol

### Authorization (`access`)

Add to `access::Action`:
- `ViewFinalGrades(CourseAccess)`: `is_admin || access.is_staff() || access.unit(UnitAbility::ViewGrades)` (any course status).
- `ManageFinalGrades(CourseAccess)`: `is_admin || access.is_owner_or_teacher() || access.unit(UnitAbility::Grade)` (excludes `CourseRole::Assistant`; added to `Action::written_course` so `CourseStatus::Archived` returns `AccessError::Archived`).
- `ViewOwnFinalGrades(CourseAccess)`: `access.role == Some(CourseRole::Student) && access.status.is_open_to_students()`.
- `ViewFormerFinalGrades { has_rows: bool }`: `has_rows` (ADR-0037).

Add `manage_final_grades: bool` to `access::CourseCan` (`access::course_can`) and `api_types::CourseCan` (`teaching::routes::api_can`).

### Endpoints

1. **Periods (staff):**
   - `GET /api/v1/courses/{id}/final-grades/periods` (`ViewFinalGrades`) -> list periods (`id`, `title`, `position`, `source`, `module_ids`, `source_period_ids`).
   - `POST /api/v1/courses/{id}/final-grades/periods` (`ManageFinalGrades`) -> create period.
   - `POST /api/v1/courses/{id}/final-grades/periods/preset` (`ManageFinalGrades`) -> apply `school_year` or `single_final` when 0 periods exist (`409` otherwise).
   - `PATCH /api/v1/courses/{id}/final-grades/periods/{period_id}` (`ManageFinalGrades`) -> rename, change `source`/`module_ids`/`source_period_ids`, or change `position`.
   - `PUT /api/v1/courses/{id}/final-grades/periods/order` (`ManageFinalGrades`) -> reorder all periods of the course (`{ period_ids: Uuid[] }`).
   - `DELETE /api/v1/courses/{id}/final-grades/periods/{period_id}` (`ManageFinalGrades`) -> `409` if grades exist or referenced by a rollup period.
2. **Board & grading (staff):**
   - `GET /api/v1/courses/{id}/final-grades` (`ViewFinalGrades`) -> returns `periods`, `target` (on `hundred`, `null` on `twelve`), `pass_mark`, `grading_scale`, and `rows` (cursor-paginated or full active + former students sorted by `surname, name`, matching `gradebook` pagination `?cursor=&limit=`). Each student row carries per-period cell: `draft_score`, `draft_status`, `draft_comment`, `published_score`, `published_status`, `published_comment`, `has_unpublished_changes`, `suggested_score`, `raw_suggested`, `unpublished_drafts`, `missing_sources`.
   - `PUT /api/v1/courses/{id}/final-grades/periods/{period_id}/students/{student_id}` (`ManageFinalGrades`) -> save draft `{ score, status, comment }`.
   - `POST /api/v1/courses/{id}/final-grades/periods/{period_id}/apply-suggested` (`ManageFinalGrades`) -> bulk-fill drafts from suggestions `{ student_ids?, overwrite }`.
   - `POST /api/v1/courses/{id}/final-grades/periods/{period_id}/publish` (`ManageFinalGrades`) -> publish drafts `{ student_ids? }`, emit `final_grade.published`.
   - `GET /api/v1/courses/{id}/final-grades/periods/{period_id}/students/{student_id}/history` (`ViewFinalGrades`) -> history list newest first.
3. **Student reads:**
   - `GET /api/v1/courses/{id}/my-final-grades` (`ViewOwnFinalGrades` or `ViewFormerFinalGrades`) -> published periods & published final grades only (never drafts; former students only see periods/courses where they have at least one published final grade row, matching `my-grades`).
   - `GET /api/v1/me/final-grades` (any authenticated user; returns empty for non-students) -> published final grades grouped/listed across all open/former courses for the `/grades` overview page.
4. **XLSX Export (Stage 2):**
   - `GET /api/v1/courses/{id}/gradebook/export.xlsx` moved from `gradebook` to `learning::courses` (or `learning::export`) keeping identical path, `ViewGradebook` check, headers, and `REPEATABLE READ, READ ONLY` transaction, appending one column per period (`"Final: <title>"` or `<period.title>` if `"Final"`) with published numeric scores or localized/plain status text before `Note`.
5. **Plugin protocol (Stage 3, additive to `api = "2"`):**
   - `events::Event::FinalGradePublished { course_id, period_id, student_id }` (`"final_grade.published"`, version 1) added to `plugins::SUBSCRIBABLE`.
   - `access::Scope::FinalGradesRead` (`"final_grades:read"`).
   - `GET /api/v1/plugin-api/courses/{id}/final-grades` (`FinalGradesRead`, `no-store`, `authorize_plugin_course`, cursor-paginated via `PluginListQuery` including optional `updated_since`) -> published final grades only (`period_id`, `period_title`, `student_id`, `score`, `status`, `comment`, `published_at`).

---

## 8. Clients (`web` and `desktop`, Stage 4)

- **Staff `/course/grades` (`Gradebook.tsx`):**
  - Mode toggle gains `"final"` (`Grade | Structure | Final grades` on `hundred`; `Grade | Final grades` on `twelve`, where `Structure` is already absent).
  - `FinalGradesBoard.tsx`:
    - Empty state in `school` mode offers 1-click presets (`"Semester 1, Semester 2 & Year"` / `"Single final"`) and `"Add period"`.
    - Period bar shows tabs/columns with source badges (`Whole course`, `Modules`, `Rollup`) and a Period Settings drawer/dialog when `can.manage_final_grades` is true.
    - Table rows mirror `Gradebook` student list (search `q`, group filter, active + read-only former students). Each cell shows published grade, draft badge if unpublished changes exist, live suggestion chip (`Suggested: 10 (9.5)` or `95 (94.6)`) with an amber unpublished-drafts indicator when `unpublished_drafts > 0`, and inline editor (score input OR status selector + comment) when `can.manage_final_grades` is true.
    - Toolbar actions: `"Apply suggested"` (with overwrite option), `"Publish drafts"` (with count + confirm dialog), and `"History"` per cell.
- **Student `/course/grades` (`StudentCourseGrades.tsx`):**
  - Renders a `"Final grades"` card at the top whenever the student has at least one published final grade in the course (numeric badge or status pill + optional teacher comment).
- **Student `/grades` (`StudentGrades.tsx`):**
  - Fetches `useMyFinalGrades()` and displays published final grade pills on each course card for the selected term.
- **i18n, Mocks, E2E:**
  - `en.ts` and `uk.ts` translations (statuses: `not_attested` -> `"Not attested"` / `"н/а"`, `exempt` -> `"Exempt"` / `"звільнено"`, `passed` -> `"Passed"` / `"зараховано"`, `failed` -> `"Failed"` / `"не зараховано"`).
  - MSW handlers in `web/src/mocks/handlers/` and Playwright `web/e2e/final-grades.spec.ts`.

---

## 9. Enforcement and Tests

- `server/tests/architecture.rs`: `final_grades` unit at layer 11, strict `Some(schema) == unit.schema` check for raw schema reads, `"final_grades.published_final_grades"` in `DECLARED_VIEWS`, sibling dependency check between `progress` and `final_grades`.
- `server/tests/authorization.rs`: register every new `/courses/{id}/final-grades...`, `/me/final-grades`, and `/plugin-api/courses/{id}/final-grades` endpoint.
- Build/test gates per stage: `CARGO_BUILD_JOBS=2`, per-crate `cargo test -p <crate> --no-run`, `SQLX_OFFLINE=true cargo check --workspace --all-targets --all-features`, `cargo sqlx prepare --workspace --all-features -- --all-targets`, targeted server integration tests (`final_grades`, `courses`, `gradebook`, `plugin_events`, `architecture`, `authorization`), and `npm run typecheck && npm run build` + Playwright specs in `web/`.

---

## 10. Stages

Stacked PRs in `vumlo-core` (stopping for review after each PR), followed by one PR in `vumlo-plugins`:

| # | PR / Branch | Scope |
|---|---|---|
| 1 | `feat/final-grades-core` | `events`, `access`, `api-types`, `gradebook` helpers, migration `0061`, `final_grades` crate (periods, presets, suggestions, draft/publish/history, student reads), server wiring & integration tests |
| 2 | `feat/final-grades-flows-export` | Move `POST /courses` to `learning` (university auto-period), template period copy, course delete guard/purge, move `gradebook/export.xlsx` to `learning` with published final-grade columns |
| 3 | `feat/final-grades-plugins` | `Scope::FinalGradesRead`, `plugins::SUBSCRIBABLE` (`final_grade.published`), `GET /plugin-api/courses/{id}/final-grades`, delivery/authz tests, OpenAPI check |
| 4 | `feat/final-grades-web` | Regenerated `schema.d.ts`, `hooks/finalGrades.ts`, `Gradebook` Final grades mode & `FinalGradesBoard`, student `/course/grades` & `/grades` surfaces, `en`/`uk` i18n, MSW mocks, `e2e/final-grades.spec.ts`, `CHANGELOG.md` |
| 5 | `vumlo-plugins` (follow-up repo PR) | Update `vumlo_plugins` SDK (`SUBSCRIBABLE`, `SCOPES`, `FakeCore`, `client.py`, `openapi_plugin_api.json`) |
