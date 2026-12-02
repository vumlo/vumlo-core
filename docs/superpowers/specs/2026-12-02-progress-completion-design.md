# Progress: per-activity completion policies and course completion

Status: accepted by the owner on 2026-12-02 (ADR-0099), not built. Roadmap item 4, stacked on `refactor/drop-assignment-type` (ADR-0098).

## 1. Intent

ADR-0092 introduced item completion (`done`) only as an access-rule building block, computed on read from fixed per-type rules (`Marked` for resources, `Graded` for `no_submission`, `SubmittedOrGraded` for submission assignments). ADR-0097 and ADR-0098 moved `CompletionPolicy` onto `ActivityType`, leaving per-activity teacher configuration, course completion, completion events, and progress views for Roadmap item 4.

Deliver a complete vertical slice:

1. **Per-activity completion policies.** Teachers choose how each item in a course completes (`none`, `marked`, `submitted`, `graded`, or `score_at_least`), constrained by the item type's capabilities.
2. **Configurable course completion.** A course tracks progress under one of three modes: `all_tracked` (default), `all_tracked_and_pass_mark` (strictly coupled to `gradebook.pass_mark` on the `hundred` scale), or `off`.
3. **Live completion state with emit-once events.** Item and course `done` always reflect current truth, while `activity.completed` and `course.completed` emit at most once per `(student, item)` or `(student, course)` so toggles and teacher edits never spam webhooks.
4. **Plugin exposure (additive to `api = "2"`).** Plugins can subscribe to `activity.completed` and `course.completed` and read course progress under a new `progress:read` scope.
5. **Student progress UI and staff progress matrix.** Students see their course progress bar, completion badge, and item requirement hints; staff see a filterable Students × Tracked Items progress matrix and configure item/course completion settings.

### Goals

- Completion is always derived from `CompletionPolicy` and course settings — never emitted directly from `submission.submitted`.
- Clean crate boundaries: no upward dependencies, no cross-schema table reads (views only), and every crate owns only invariants it can enforce.
- Consistent behavior across single-student synchronous actions, course-wide teacher edits (via an internal outbox job), and `vumlo-cli facts rebuild`.

### Non-goals

- A `viewed` (open-to-complete) item policy (would require mutating GET requests, breaking `ETag` caching and offline reads).
- XLSX/CSV export of the staff progress matrix.
- Custom per-course item/module rule lists beyond the three course completion modes (`all_tracked`, `all_tracked_and_pass_mark`, `off`).
- Certificates, badges, or external issuing workflows.
- `vumlo-plugins` Python SDK changes inside `vumlo-core` (tracked as a follow-up PR in the `vumlo-plugins` repository).

### Anti-goals

- Emitting `activity.completed` or `course.completed` straight from `submission.submitted` without checking the item's or course's policy.
- Re-emitting `activity.completed` when a student marks, unmarks, and re-marks an item.
- Silently degrading `all_tracked_and_pass_mark` into `all_tracked` when `gradebook.pass_mark` is absent or cleared.
- Putting `gradebook` logic in `teaching`, or putting course completion tables in a crate that cannot read `gradebook`.

---

## 2. Approaches

### Crate layering (`progress` crate at layer 11)

- **Approach A (chosen):** Keep item-level completion policies and `content.facts` in `content` (layer 8, needed at that layer by `content::rules` for access rules), and introduce a new `progress` crate (`backend/crates/learning/progress`, schema `progress`) at layer 11 above `gradebook` (`teaching < content < assessment < gradebook < progress < learning`). `progress` owns `progress.course_settings` and `progress.course_completions`, and exposes the completion-settings, `my-progress`, and staff `progress` endpoints. `learning` flows (layer 12) coordinate cross-layer transitions (`gradebook` settings vs `progress` settings, synchronous completion checks, and the outbox recheck worker).
- **Approach B (rejected):** Store `completion_mode` in `teaching.courses` and `course_completions` in `content`. Rejected because `teaching` (layer 7) cannot read `gradebook.pass_mark` (layer 10) to enforce `all_tracked_and_pass_mark` invariants, and `content` (layer 8) cannot compute `all_tracked_and_pass_mark` either. A crate should own only tables whose invariants it can enforce.

### Item policies without `viewed`

- **Approach A (chosen):** Five policies: `none`, `marked`, `submitted` (submission or grade), `graded`, and `score_at_least(points)`. Every policy evaluates purely from existing `content.facts` columns (`submitted_at`, `published_score`, `marked_at`).
- **Approach B (rejected):** Six policies including `viewed`, requiring a `POST /items/{id}/view` mutation and desktop offline queue support. Rejected to keep reads pure and offline-safe.

### Course completion definition

- **Approach A (chosen):** Course-wide mode: `all_tracked` (default — all published items with `completion_policy != 'none'`), `all_tracked_and_pass_mark` (plus published course total `>= gradebook.pass_mark`), or `off`. Strict coupling: `all_tracked_and_pass_mark` requires `hundred` scale and a set `pass_mark`.
- **Approach B (rejected):** Automatic-only (`all_tracked` with no `pass_mark` or `off`), or a bespoke per-course `access_rule` condition list. Rejected as either too inflexible (`pass_mark` already exists in ADR-0089) or unnecessarily complex.

### Reversibility and event emission

- **Approach A (chosen):** Live completion state (`completed_at` clears if unmarked, retracted, or a new tracked item is published) paired with monotonic emit-once tracking (`completed_announced_at` on `content.facts` and `progress.course_completions`, set on first completion and never cleared). Events emit only on first completion (`completed_announced_at IS NULL`).
- **Approach B (rejected):** Emit on every `false -> true` transition (causes webhook spam on mark/unmark toggles), or sticky completion that never clears `completed_at` when a teacher adds a new required item.

### Re-evaluation on teacher edits

- **Approach A (chosen):** Synchronous evaluation inside the transaction for single-student actions (`submission.submitted`, `grade.publication_changed`, `mark_done`, `unmark_done`), and an internal outbox event `course.progress_recheck` for course-wide teacher edits (policy change, item/module publish/unpublish/delete, course completion mode change, or gradebook settings/groups/placement change when `all_tracked_and_pass_mark` is active).
- **Approach B (rejected):** Synchronous roster-wide recompute inside every teacher PATCH/DELETE transaction (heavy lock contention on large courses), or never emitting retroactive events on teacher edits.

---

## 3. Per-activity completion policies (`activity` + `content`)

### Policy model (`activity`)

`activity::CompletionPolicy` gains five variants:

| Variant | Wire `kind` | Wire `points` | Satisfied when (`Progress`) |
|---|---|---|---|
| `None` | `"none"` | absent | `false` (item is not tracked for completion) |
| `Marked` | `"marked"` | absent | `progress.marked` |
| `SubmittedOrGraded` | `"submitted"` | absent | `progress.submitted \|\| progress.graded` |
| `Graded` | `"graded"` | absent | `progress.graded` |
| `ScoreAtLeast(Decimal)` | `"score_at_least"` | `"..."` (string) | `progress.published_score.is_some_and(\|s\| s >= min)` |

`activity::Progress` becomes:

```rust
pub struct Progress {
    pub submitted: bool,
    pub graded: bool,
    pub marked: bool,
    pub published_score: Option<Decimal>,
}
```

### Capability rules and defaults

`ActivityType::default_completion(&self)` (replacing or renaming `completion()` — kept clear in `activity`) returns the type's default policy when a new item is created without an explicit policy:

- `lecture`, `shared_file`: `Marked`
- `no_submission`: `Graded`
- `text`, `file`, `form`, `quiz`: `SubmittedOrGraded`
- Module-provided types: whatever `default_completion()` they return (`Missing` returns `Graded`).

Whether a policy is allowed for an available type depends solely on `Capabilities` (uniform across built-in and module types):

- `None`, `Marked`: allowed on **every** available type (both resources and assignments, so teachers can let students self-check optional or practice assignments).
- `SubmittedOrGraded`: requires `capabilities.submissions == true`.
- `Graded`, `ScoreAtLeast(_)`: requires `capabilities.graded == true`.
- `Missing` (`!available()`): all writes are already refused.

### Policy validation invariants (`content`)

1. **`score_at_least` points:** Must parse via `activity::parse_decimal`, be `> 0`, have scale `<= 2`, and be `<= max_points` of the assignment (`422` on `completion_policy.points` otherwise). If `points` is supplied for any other policy kind, return `422` on `completion_policy.points`.
2. **Lowering `max_points`:** On `PATCH /items/{id}`, validate `completion_min_score <= effective_max_points` (using the new `max_points` if provided, and the new policy if provided, otherwise the stored values). If lowering `max_points` would drop below the stored `completion_min_score`, return `422` on `max_points`.
3. **Interaction with `access_rule` (ADR-0092):**
   - Setting an item's policy to `none` while any `content.access_conditions` row in the course targets `Completed(Item(id))` is refused with `409 Conflict`.
   - Setting an `access_rule` with `Completed(Item(id))` targeting an item whose `completion_policy` is `none` is refused with `422` on `access_rule.all[i].item_id`.
   - `content::rules::is_done(Node::Module(m), structure, facts)`: a module is complete when it has at least one visible tracked item (`policy != none`) and every visible tracked item in the module (and its sub-modules) is in `facts.done_items`. A module with zero tracked items is `false` (not done).
4. **Manual marking (`PUT/DELETE /items/{id}/completion`):** Allowed whenever the item's **stored** `completion_policy == CompletionPolicy::Marked` (whether the item is a resource or an assignment). Any other policy returns `409 Conflict`.
5. **Template / course copy (`content::copy_course_content`):** Copies `completion_policy` and `completion_min_score` verbatim onto copied items.

---

## 4. Course completion (`progress`, layer 11)

### Crate placement and dependencies

New crate `backend/crates/learning/progress` (package name `progress`, schema `progress`) at layer 11 (`architecture.rs` shifts `learning` to 12, `plugins` to 13, `server` to 14):

- Allowed lower crates: `common`, `access`, `events`, `vumlo-config`, `teaching`, `content`, `assessment`, `gradebook`, `activity`, `api-types`.
- Lower schema reads strictly through declared views (`teaching.course_list`, `teaching.effective_members`, `content.module_list`, `content.item_list`, `content.fact_list`, `gradebook.published_grades`, and `gradebook` public service/read functions where layout calculation is needed).
- Writes strictly to `progress.*` tables (`progress.course_settings`, `progress.course_completions`).

### Course completion modes

`progress.course_settings` stores `completion_mode` per course (lazy-defaulting to `all_tracked` when no row exists, mirroring `gradebook.course_settings`):

| Mode | Wire value | Satisfied for an active student when |
|---|---|---|
| `AllTracked` (default) | `"all_tracked"` | Course has `>= 1` visible tracked item AND all visible tracked items have `completed_at IS NOT NULL` |
| `AllTrackedAndPassMark` | `"all_tracked_and_pass_mark"` | `AllTracked` holds AND the student's **published** course total `>= gradebook.pass_mark` |
| `Off` | `"off"` | Never (`completed_at` stays `NULL`; progress UI hidden) |

Visible tracked items of a course = items in `content.items` where:
- `course_id = course.id` on a regular course (`teaching.course_list.kind = 'regular'`) that is open to students (`status IN ('published', 'archived')`; `draft` and `template` courses are never evaluated or backfilled)
- `status = 'published'` and `(publish_at IS NULL OR publish_at <= now())`
- `completion_policy != 'none'`
- The item's module (and parent module, if a sub-module) is `status = 'published'` and `(publish_at IS NULL OR publish_at <= now())`.

Only **active students** on `teaching.effective_members` (`role = 'student'`) are tracked for course completion and completion events (never teachers, assistants, admins without student role, disabled users, or former students). Live completion re-evaluation and event emission (`activity.completed`, `course.completed`, `CourseProgressRecheck`) run only on regular `published` courses; `archived` courses are read-only and keep their existing `content.facts` and `progress.course_completions` (author's call).

### Strict `pass_mark` coupling

- `PUT /courses/{id}/completion-settings` with `mode = "all_tracked_and_pass_mark"`:
  - Checks `grading_scale == GradingScale::Hundred` (`422` on `mode` if `Twelve`).
  - Reads `gradebook::course_settings` (or `gradebook::pass_mark`) and requires `pass_mark.is_some()` (`422` on `mode` if unset).
- `PUT /courses/{id}/gradebook/settings`:
  - Moves to a `learning` flow (`learning::courses::update_gradebook_settings`, keeping the exact URL `/courses/{id}/gradebook/settings` and calling `gradebook::update_settings` + `progress::has_pass_mark_mode`).
  - Clearing `pass_mark` (`pass_mark: null`) while `progress` has `completion_mode == all_tracked_and_pass_mark` is refused with `409 Conflict`.
  - Changing `target`, `pass_mark` (to a new non-null value), or `layout` (or changing gradebook groups/placement) while `all_tracked_and_pass_mark` is active emits `Event::CourseProgressRecheck { course_id }`.
- Course lifecycle hooks in `learning::courses::lifecycle`:
  - `delete`: calls `progress::purge_course` (alongside `gradebook::purge_course` and `assessment::purge_course`).
  - `make_template` and `create_from_template`: calls `progress::copy_settings` so templates preserve `completion_mode`.

### Published total for `all_tracked_and_pass_mark`

The student's total checked against `pass_mark` uses **published grades only** (CLAUDE.md section 6: students never trigger completion or unlock content from a teacher's unpublished draft grade). `gradebook` exposes a pure/read helper using `gradebook::layout::summarize` over `gradebook.published_grades` and the course's `gradebook.groups` / `placements` so `progress` computes the exact same `total` a student sees in `my-grade-summary`.

---

## 5. Live state, emit-once events, and re-evaluation

### Events (`events::Event`)

1. `ActivityCompleted { course_id: Uuid, item_id: Uuid, student_id: Uuid }`
   - `kind()` = `"activity.completed"`, version `1`.
   - Plugin-subscribable (`SUBSCRIBABLE`).
2. `CourseCompleted { course_id: Uuid, student_id: Uuid }`
   - `kind()` = `"course.completed"`, version `1`.
   - Plugin-subscribable (`SUBSCRIBABLE`).
3. `CourseProgressRecheck { course_id: Uuid }`
   - `kind()` = `"course.progress_recheck"`, version `1`.
   - Internal only (NOT in `plugins::SUBSCRIBABLE`, verified by test in `plugins/src/tests.rs`).

### Live state + emit-once retention invariant

On `content.facts`:
- `completed_at: Option<DateTime<Utc>>` — current completion timestamp (`NULL` when policy is currently unmet or policy is `none`).
- `completed_announced_at: Option<DateTime<Utc>>` — timestamp when `activity.completed` was first emitted for `(item_id, student_id)`. Monotonic: once set, **never cleared**.
- Table constraint `content.facts`: `CHECK (submitted_at IS NOT NULL OR published_score IS NOT NULL OR marked_at IS NOT NULL OR completed_at IS NOT NULL OR completed_announced_at IS NOT NULL)`.
- **Row retention:** `content::repo::unmark_done` and `content::repo::clear_source_facts` only delete a `content.facts` row when all five nullable timestamp/score columns (`submitted_at`, `published_score`, `marked_at`, `completed_at`, `completed_announced_at`) would become `NULL`. If `completed_announced_at IS NOT NULL`, the row is updated to `NULL` out the cleared fields and kept so a subsequent re-mark or re-submission does not emit `activity.completed` a second time.

On `progress.course_completions`:
- `(course_id, student_id)` primary key.
- `completed_at: Option<DateTime<Utc>>` — current course completion timestamp (`NULL` when currently incomplete).
- `completed_announced_at: Option<DateTime<Utc>>` — monotonic first-announcement timestamp (never cleared).
- `updated_at: DateTime<Utc>`.

Emission rule for both items and courses:
- Compute `now_met: bool` from current policy + facts (and `pass_mark` for courses).
- An item or course can only **announce** (`completed_announced_at`) and emit `activity.completed` / `course.completed` when the course is `kind = 'regular' AND status = 'published'` AND (for items) the item, its module, and any parent module are all `published` with `publish_at IS NULL OR publish_at <= now()`. (Author's call: prevents burning emit-once state or sending plugins an `item_id` that returns `404` while an item or course is still a draft or scheduled for the future.)
- If `now_met`:
  - Set `completed_at = COALESCE(completed_at, now())`.
  - If `completed_announced_at IS NULL` AND the target is visible to students (above) AND the student is currently an active student on `teaching.effective_members`: set `completed_announced_at = now()` and emit `ActivityCompleted` / `CourseCompleted` in the same transaction.
- If `!now_met`:
  - Set `completed_at = NULL`, leave `completed_announced_at` untouched, emit nothing.

### Sync vs async evaluation

1. **Single-student synchronous paths** (evaluated inside the request/subscriber transaction in lock order):
   - `submission.submitted` subscriber (via `learning::facts` -> sync `content.facts` -> evaluate item completion -> evaluate course completion for `(course_id, student_id)`).
   - `grade.publication_changed` subscriber (via `learning::facts` -> sync `content.facts` -> evaluate item completion -> evaluate course completion for `(course_id, student_id)`).
   - `mark_done` / `unmark_done` flow (`learning::items` or `learning::progress` wrapping `content::mark_done`/`unmark_done` -> evaluate item completion -> evaluate course completion for `(course_id, student_id)`).
   - Lock order: always acquire `content::lock_facts` before `progress` row locks on `(course_id, student_id)` so concurrent writers serialize without deadlocks.
2. **Course-wide teacher edits (asynchronous outbox handler `course.progress_recheck`):**
   - Emitted in the same transaction when:
     - `PATCH /items/{id}` changes `completion_policy` or `publish_at`.
     - `POST /items/{id}/publish`, `POST /modules/{id}/publish`, `POST /courses/{id}/publish`, or `DELETE /items/{id}` / `DELETE /modules/{id}` changes visible tracked items.
     - `PUT /courses/{id}/completion-settings` changes `completion_mode`.
     - `gradebook` settings (`target`, `pass_mark`, `layout`), groups, or placements change on a course whose `completion_mode == all_tracked_and_pass_mark`.
     - `enrollment.changed` adds a student or changes roster membership (recheck that course so a newly enrolled student who already holds state, or course edge cases, stays consistent).
   - The `learning::progress_recheck` outbox handler (`events::Handlers` in `learning::event_handlers`) skips non-regular or non-`published` courses (`draft`/`archived`/`template`), acquires a per-course advisory lock (or `content::lock_facts` for the course), re-evaluates all active students on `teaching.effective_members` against current `content.facts` and course settings, updates `completed_at` / `completed_announced_at` on `content.facts` and `progress.course_completions`, and emits `activity.completed` / `course.completed` for any newly completed unannounced visible pairs.
   - Note on `publish_at` in the future: the existing 30 s scheduler (`learning::schedule`) triggers `announce_visible` when `publish_at` passes; when `announce_visible` marks items newly visible, it also emits `CourseProgressRecheck { course_id }` so scheduled item releases re-evaluate course completion promptly.
3. **`vumlo-cli facts rebuild [--course ID]` (`learning::rebuild_facts`):**
   - Rebuilds `content.facts` source fields, recomputes `completed_at` for every row, and recomputes `progress.course_completions.completed_at` across active students.
   - Silently stamps `completed_announced_at = COALESCE(completed_announced_at, completed_at)` where `completed_at IS NOT NULL` without emitting `activity.completed` or `course.completed` events (rebuild is administrative recovery, never an event storm).

---

## 6. Data model (migrations `0059` and `0060`)

### Migration `0059_item_completion_policy.sql` (Stage 1)

1. Alter `content.items`:
   - `completion_policy text NOT NULL DEFAULT 'marked'`
   - `completion_min_score numeric(6,2)`
   - Backfill existing rows from `kind` and `type`:
     - `kind = 'resource'` -> `'marked'`
     - `type = 'no_submission'` -> `'graded'`
     - all other assignments -> `'submitted'`
   - Add CHECK constraints:
     - `completion_policy IN ('none', 'marked', 'submitted', 'graded', 'score_at_least')`
     - `(completion_policy = 'score_at_least') = (completion_min_score IS NOT NULL)`
     - `completion_min_score IS NULL OR completion_min_score > 0`
2. Recreate `content.item_list` view to expose `completion_policy` and `completion_min_score` alongside existing columns.
3. Alter `content.facts`:
   - Add `completed_at timestamptz` and `completed_announced_at timestamptz`.
   - Drop and recreate the row presence CHECK constraint to include `completed_at IS NOT NULL OR completed_announced_at IS NOT NULL`.
   - Silent backfill for existing `content.facts` rows: set `completed_at = COALESCE(marked_at, submitted_at, now())` where the item's backfilled `completion_policy` is currently satisfied, and set `completed_announced_at = completed_at` only where the item, its module, any parent module, and its regular course (`status IN ('published', 'archived')`) are currently visible to students.
4. Declare view `content.fact_list`:
   - `SELECT item_id, student_id, submitted_at, published_score, marked_at, completed_at FROM content.facts;`
   - Leaves out nothing sensitive (read by `progress` at layer 11). Registered in `architecture.rs` `DECLARED_VIEWS`.

### Migration `0060_progress.sql` (Stage 2)

1. `CREATE SCHEMA progress;`
2. `progress.course_settings`:
   - `course_id uuid PRIMARY KEY REFERENCES teaching.courses (id) ON DELETE CASCADE`
   - `completion_mode text NOT NULL DEFAULT 'all_tracked' CHECK (completion_mode IN ('all_tracked', 'all_tracked_and_pass_mark', 'off'))`
   - `updated_at timestamptz NOT NULL DEFAULT now()`
3. `progress.course_completions`:
   - `course_id uuid NOT NULL REFERENCES teaching.courses (id) ON DELETE CASCADE`
   - `student_id uuid NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE`
   - `completed_at timestamptz`
   - `completed_announced_at timestamptz`
   - `updated_at timestamptz NOT NULL DEFAULT now()`
   - `PRIMARY KEY (course_id, student_id)`
   - `CREATE INDEX course_completions_student_idx ON progress.course_completions (student_id);`
4. Silent backfill of `progress.course_completions` for existing active students on regular courses with `status IN ('published', 'archived')` whose courses currently satisfy `all_tracked` (sets both `completed_at` and `completed_announced_at` to `now()` without emitting events). Draft and template courses are not backfilled.

*(Note: `VIEW_READS` in `architecture.rs` is unaffected because `progress` reads `teaching.*`, `content.*`, and `gradebook.*` in SQL queries via declared views rather than cross-schema SQL views.)*

---

## 7. API and plugin protocol

### Item DTOs (`api-types`, Stage 1)

`CompletionPolicyDto`:

```json
{ "kind": "none" | "marked" | "submitted" | "graded" | "score_at_least", "points"?: "80" }
```

- Added as `completion_policy: CompletionPolicyDto` on `Item` and `ItemSummary`.
- Added as optional `completion_policy: Option<CompletionPolicyDto>` on `CreateItemRequest` (defaults to the type's `default_completion()`) and `UpdateItemRequest` (omitted keeps current policy).

### Authorization (`access`, Stage 2)

Three new `Action` variants over `CourseAccess` (matching `access/src/lib.rs` patterns):
- `ViewOwnProgress(CourseAccess)`: mirrors `ViewOwnGrades(CourseAccess)` (`access.role == Some(CourseRole::Student) && access.status.is_open_to_students()`). Active students on published or archived courses only; staff, admins, unit viewers, and draft courses receive `403` (or `404` when not on the roster). (Author's call: matches `GET /courses/{id}/my-grade-summary` rather than inventing a separate former-student historical membership table.)
- `ViewProgress(CourseAccess)`: course teachers, assistants, admins, and unit grants with `UnitAbility::ViewGrades` (matching `ViewGradebook`).
- `ManageProgress(CourseAccess)`: `is_admin || access.is_staff() || access.unit(UnitAbility::EditContent) || access.unit(UnitAbility::ManageCourses)` (includes `CourseRole::Assistant`, matching `EditContent`, `EditCourse`, and `ManageGradebook`), and belongs to `written_course()` so archived courses return `409 Conflict` (`AccessError::Archived`). Exposed on `CourseCan` as `manage_progress: bool`. (Author's call.)

### Course progress endpoints (Stage 2)

1. `GET /api/v1/courses/{id}/completion-settings` (`ViewCourse`)
   - Returns `{ "mode": "all_tracked" | "all_tracked_and_pass_mark" | "off" }`.
2. `PUT /api/v1/courses/{id}/completion-settings` (`ManageProgress`)
   - Body `{ "mode": ... }`. Enforces `all_tracked_and_pass_mark` scale (`hundred`) and `pass_mark.is_some()` (`422` otherwise); writes audit entry (`course.completion_settings`); emits `CourseProgressRecheck { course_id }`.
3. `GET /api/v1/courses/{id}/my-progress` (`ViewOwnProgress`)
   - Returns:
     ```json
     {
       "mode": "all_tracked",
       "completed_count": 4,
       "total_count": 6,
       "course_completed": false,
       "completed_at": null,
       "pass_mark": null,
       "current_total": null,
       "pass_mark_met": null
     }
     ```
   - When `mode === "all_tracked_and_pass_mark"`, `pass_mark`, `current_total`, and `pass_mark_met` are populated from published grades only (never draft grades); otherwise those three fields are `null`. When `mode === "off"`, returns `{ mode: "off", completed_count: 0, total_count: 0, course_completed: false, completed_at: null, pass_mark: null, current_total: null, pass_mark_met: null }` so UI hides progress.
4. `GET /api/v1/courses/{id}/progress` (`ViewProgress`)
   - Query params: `q?: string` (filters student name/surname/email), `status?: "all" | "completed" | "in_progress" | "not_started"` (unpaged over active students sorted by `surname, name`).
   - Returns:
     ```json
     {
       "mode": "all_tracked",
       "pass_mark": null,
       "items": [
         { "id": "...", "module_id": "...", "title": "...", "item_type": "quiz", "completion_policy": { "kind": "submitted" } }
       ],
       "students": [
         {
           "student_id": "...",
           "name": "...",
           "surname": "...",
           "completed_count": 4,
           "total_count": 6,
           "course_completed": false,
           "completed_at": null,
           "current_total": null,
           "pass_mark_met": null,
           "items": [
             { "item_id": "...", "done": true, "completed_at": "..." }
           ]
         }
       ]
     }
     ```
   - `pass_mark`, `current_total`, and `pass_mark_met` are populated only when `mode === "all_tracked_and_pass_mark"` and are `null` otherwise (matching `my-progress`). When `mode === "off"`, returns `200` with `{ mode: "off", pass_mark: null, items: [], students: [...] }` where every active student has `completed_count: 0, total_count: 0, course_completed: false, completed_at: null, current_total: null, pass_mark_met: null, items: []` (author's call).

### Plugin protocol (Stage 3, additive to `api = "2"`)

- `plugins::SUBSCRIBABLE`: add `"activity.completed"` and `"course.completed"`.
  - Payloads (IDs only, matching ADR-0075):
    - `activity.completed`: `{ "course_id": uuid, "item_id": uuid, "student_id": uuid }`
    - `course.completed`: `{ "course_id": uuid, "student_id": uuid }`
  - Both are course-scoped: delivered only to enabled plugins subscribed to the event whose `CourseScope` allows `course_id`.
- `access::Scope::ProgressRead` (`"progress:read"`).
- `GET /api/v1/plugin-api/courses/{id}/progress` (`progress:read`, `no-store`, course-grant scoped via `authorize_plugin_course`, `404` if course missing, `403` if outside grant or missing scope, cursor-paginated over `student_id` via `PluginListQuery`):
  - Returns `{ "items": [{ "student_id": uuid, "completed_count": i64, "total_count": i64, "course_completed": bool, "completed_at": DateTime<Utc> | null }], "next_cursor": string | null }`.
  - Only active students (`teaching.effective_members` with `role = 'student'`); no names, emails, or draft scores. When `mode === "off"`, returns `200` with `completed_count: 0, total_count: 0, course_completed: false, completed_at: null` per active student (author's call, matching `my-progress`).
- Cross-repo follow-up (separate PR in `vumlo-plugins`): update `SUBSCRIBABLE`, `SCOPES`, `FakeCore`, `PluginClient.course_progress(...)`, and `openapi_plugin_api.json` in `vumlo_plugins`.

---

## 8. Clients (`web` and `desktop`, Stage 4)

- **Course settings (`CourseSettings.tsx`):** New "Completion" section (editable when `can.manage_progress` is true, read-only otherwise) choosing `all_tracked`, `all_tracked_and_pass_mark`, or `off`. `all_tracked_and_pass_mark` is disabled with an inline explanation when `institution.grading_scale === "twelve"` or `gradebook.pass_mark` is unset. Clearing `pass_mark` in `GradebookStructure.tsx` when `all_tracked_and_pass_mark` is active surfaces the server's `409` message clearly (or disables clearing with a hint).
- **Item authoring (`LectureEditor.tsx`, `FileItemEditor.tsx`, `AssignmentSettings.tsx`, `QuizBuilder.tsx`, `FormBuilder.tsx`):** Add a shared `CompletionPolicyField` component showing only policies permitted by the item type's capabilities (using a small client-side capability map matching `activity::Capabilities` for built-ins, defaulting safely for unknown/module types) and a `points` input when `score_at_least` is selected.
- **Student course & item views (`CourseHeader.tsx`, `StudentContent.tsx`, `DoneButton.tsx`):**
  - When a student views a course with `mode !== "off"`, `CourseHeader` (or top of `StudentContent`) renders a compact progress bar (`completed_count / total_count`, course completed pill when `course_completed`, and `pass_mark` status when `all_tracked_and_pass_mark`).
  - `StudentContent` displays each item's completion requirement hint (e.g., "Mark as done", "Submit to complete", "Graded to complete", "Score at least X to complete"; none for `none`).
  - `DoneButton` renders on **any** item (resource or assignment) whenever `item.standing && item.completion_policy.kind === "marked"`.
- **Staff Progress tab (`CourseHeader.tsx`, `web/src/app/course/progress/page.tsx`, `CourseProgress.tsx`):**
  - `CourseTab` adds `"progress"` (`/course/progress?id=...` query-string route so Tauri desktop static export `next build` works cleanly per ADR-0057).
  - Visible in `CourseHeader` tabs when `can.view_grades` is true.
  - `CourseProgress` renders a table of active students × visible tracked items with checkmarks/timestamps, per-student `completed_count / total_count`, course completed badge, search filter (`q`), and status filter (`all` | `completed` | `in_progress` | `not_started`).
- **i18n, mocks, e2e:** Translations in `en.ts` and `uk.ts`, MSW handlers in `web/src/mocks/handlers/`, and `web/e2e/progress.spec.ts`.

---

## 9. Enforcement and tests

- `server/tests/architecture.rs`:
  - Add `Unit { name: "progress", dir: "learning/progress/src", schema: Some("progress"), layer: 11 }` and shift `learning` (12), `plugins` (13), `server` (14).
  - Add `"progress"` to `MODULES` (or update the layer rules so `gradebook < progress < learning` holds).
  - Add `"content.fact_list"` to `DECLARED_VIEWS`.
- `server/tests/authorization.rs`:
  - Register `GET /courses/{id}/completion-settings`, `PUT /courses/{id}/completion-settings`, `GET /courses/{id}/my-progress`, `GET /courses/{id}/progress`, and `GET /plugin-api/courses/{id}/progress`.
- `plugins/src/tests.rs`:
  - Assert `"course.progress_recheck"` is NOT in `SUBSCRIBABLE`.
- Build/test gates per stage: `CARGO_BUILD_JOBS=2`, per-crate `cargo test -p <crate> --no-run`, `SQLX_OFFLINE=true cargo check --workspace --all-targets --all-features`, `cargo sqlx prepare --workspace --check -- --all-targets`, targeted server integration tests (`progress`, `facts`, `plugin_events`, `architecture`, `authorization`), and `pnpm typecheck && pnpm build` + Playwright specs in `web/`.

---

## 10. Stages

Stacked PRs in `vumlo-core` (stopping for review after each PR), followed by one PR in `vumlo-plugins`:

| # | PR / Branch | Scope |
|---|---|---|
| 1 | `feat/progress-item-policies` | `activity` 5-variant `CompletionPolicy`, migration `0059`, `content` policy validation & `mark_done` generalization, sync `activity.completed` (emit-once + row retention), `vumlo-cli facts rebuild` item updates |
| 2 | `feat/progress-course-completion` | New `progress` crate (layer 11), migration `0060`, `CourseCompleted` + `CourseProgressRecheck`, `learning` flows (gradebook `pass_mark` guard, sync + worker recheck, lifecycle purge/copy, `facts rebuild`), API endpoints & authz |
| 3 | `feat/progress-plugins` | `plugins::SUBSCRIBABLE` (`activity.completed`, `course.completed`), `Scope::ProgressRead`, `GET /plugin-api/courses/{id}/progress`, delivery/authz tests, OpenAPI update |
| 4 | `feat/progress-web` | Regenerated `openapi.json` & `schema.d.ts`, authoring policy/mode pickers, student progress bar & `DoneButton` update, staff `/course/progress` matrix, `en`/`uk` i18n, MSW mocks, `e2e/progress.spec.ts`, `CHANGELOG.md` |
| 5 | `vumlo-plugins` (follow-up repo PR) | Update `vumlo_plugins` SDK (`SUBSCRIBABLE`, `SCOPES`, `FakeCore`, `client.py`, `openapi_plugin_api.json`) |
