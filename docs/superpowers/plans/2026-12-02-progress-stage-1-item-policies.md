# Progress Stage 1: Per-Activity Completion Policies and `activity.completed` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Teachers can configure per-item completion policies (`none`, `marked`, `submitted`, `graded`, `score_at_least`), item completion evaluates from `content.facts` and emits `activity.completed` once per student/item when visible, and `vumlo-cli facts rebuild` restores item completion silently.

**Architecture:** Extend `activity::CompletionPolicy` and `activity::Progress` with the 5 policies and capability validation, add migration `0059_item_completion_policy.sql` (`content.items`, `content.item_list`, `content.facts`, `content.fact_list`), update `content` and `learning::facts` to keep `completed_at` live and `completed_announced_at` monotonic (never deleting a `content.facts` row while `completed_announced_at IS NOT NULL`), and emit `events::Event::ActivityCompleted` only when visible to students.

**Tech Stack:** Rust 2024, Axum, SQLx (PostgreSQL, offline `.sqlx` metadata), `rust_decimal`, `utoipa`, `sqlx::migrate`.

**Spec:** `docs/superpowers/specs/2026-12-02-progress-completion-design.md` (ADR-0099, Stage 1 of 4; branch `feat/progress-item-policies` stacked on `docs/progress-completion`).

## Global Constraints

- Completion is always derived from `CompletionPolicy` and course settings — never emitted directly from `submission.submitted`.
- Clean crate boundaries: no upward dependencies, no cross-schema table reads (views only), and every crate owns only invariants it can enforce.
- `content.facts` row retention: never delete a `content.facts` row while `completed_announced_at IS NOT NULL`; `completed_announced_at` is monotonic and never cleared.
- Only regular `published` courses with visible items/modules (`status = 'published'` and `publish_at IS NULL OR publish_at <= now()`) and active students on `teaching.effective_members` (`role = 'student'`) set `completed_announced_at` or emit `activity.completed`.
- All verification runs use `CARGO_BUILD_JOBS=2` one command at a time; check each edited crate with `cargo test -p <crate> --no-run` and `SQLX_OFFLINE=true cargo check --workspace --all-targets --all-features` and `cargo sqlx prepare --workspace --check -- --all-targets`.

## Review Focus

1. **Mark → unmark → re-mark does not emit a second `activity.completed`:** Unmarking a `marked` item clears `marked_at` and `completed_at` while retaining the `content.facts` row because `completed_announced_at` is set; re-marking sets `completed_at` again with zero new `activity.completed` outbox rows (pinned in Task 4 & Task 6).
2. **Lowering `max_points` below stored `completion_min_score` fails with `422`:** Updating an assignment's `max_points` below its stored `score_at_least` threshold without updating `completion_policy` is rejected at `max_points` (pinned in Task 4).
3. **Setting policy to `none` while an `access_rule` waits on `Completed(Item(id))` fails with `409`:** And adding `Completed(Item(id))` targeting an item whose policy is `none` fails with `422` on `access_rule.all[i].item_id` (pinned in Task 4).
4. **`Completed(Module)` with all items set to `none` evaluates to `false`:** `content::rules::is_done(Node::Module(m), ...)` ignores `none`-policy items and returns `false` when zero tracked items remain (pinned in Task 4).
5. **Unpublishing or lowering a grade below `score_at_least` clears `completed_at` and re-locks dependent items while preserving `completed_announced_at`:** Re-publishing a passing grade sets `completed_at` again without a duplicate `activity.completed` event, and grading a `draft` or future-scheduled (`publish_at > now()`) item does NOT emit `activity.completed` or set `completed_announced_at` (pinned in Task 5 & Task 6).

---

### Task 1: `activity` 5-variant `CompletionPolicy` and capability rules

**Files:**
- Modify: `backend/crates/learning/activity/src/model.rs:43-85`
- Modify: `backend/crates/learning/activity/src/missing.rs:44-55`
- Modify: `backend/crates/learning/activity/src/types/{lecture,shared_file,no_submission,text,file,form,quiz}.rs`
- Modify: `backend/crates/server/tests/activity_types.rs:25-30`
- Test: `backend/crates/learning/activity/src/model/tests.rs`

**Interfaces:**
- Produces:
  - `activity::Progress { pub submitted: bool, pub graded: bool, pub marked: bool, pub published_score: Option<Decimal> }`
  - `activity::CompletionPolicy`: `None | Marked | SubmittedOrGraded | Graded | ScoreAtLeast(Decimal)`
  - `CompletionPolicy::is_met(self, progress: Progress) -> bool`
  - `CompletionPolicy::is_tracked(self) -> bool` (`!matches!(self, Self::None)`)
  - `CompletionPolicy::allows(self, cap: Capabilities) -> bool` (`None`/`Marked` always true; `SubmittedOrGraded` requires `cap.submissions`; `Graded`/`ScoreAtLeast(_)` requires `cap.graded`)
  - `ActivityType::default_completion(&self) -> CompletionPolicy` (replaces `ActivityType::completion(&self)`; update `types/registry/tests.rs` and `content` callers to `default_completion`)

- [ ] **Step 1: Write failing unit tests in `activity/src/model/tests.rs`**

Add tests `completion_policies_evaluate_progress` and `completion_policies_check_capabilities` asserting:
- `None.is_met(..)` is always `false` and `None.is_tracked()` is `false`.
- `ScoreAtLeast(Decimal::from(75))` is `false` for `published_score: None` or `Some(74)` and `true` for `Some(75)` / `Some(80)`.
- `allows(Capabilities { graded: false, submissions: false, auto_graded: false })` accepts `None` and `Marked`, rejects `SubmittedOrGraded`, `Graded`, `ScoreAtLeast(_)`.
- `allows(Capabilities { graded: true, submissions: false, auto_graded: false })` accepts `None`, `Marked`, `Graded`, `ScoreAtLeast(_)`, rejects `SubmittedOrGraded`.
- `allows(Capabilities { graded: true, submissions: true, auto_graded: false })` accepts all 5.

- [ ] **Step 2: Run test to verify it fails**

Run: `CARGO_BUILD_JOBS=2 cargo test -p activity completion_policies`
Expected: FAIL to compile (`CompletionPolicy::None` / `ScoreAtLeast` / `allows` missing).

- [ ] **Step 3: Implement `CompletionPolicy`, `Progress`, and `default_completion` in `activity`**

Update `Progress`, `CompletionPolicy`, `ActivityType::default_completion` in `activity/src/model.rs`, update `missing.rs`, built-in types, and `server/tests/activity_types.rs` (note: keep `ActivityType::default_completion` clear and update existing `types/registry/tests.rs` assertions).

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p activity`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/learning/activity backend/crates/server/tests/activity_types.rs
git commit -m "feat(activity): add 5 completion policies and capability checks (ADR-0099)"
```

---

### Task 2: Migration `0059_item_completion_policy.sql`, `content.fact_list` view, and `events::Event::ActivityCompleted`

**Files:**
- Create: `backend/migrations/0059_item_completion_policy.sql`
- Modify: `backend/crates/events/src/model.rs:22-199`
- Modify: `backend/crates/server/tests/architecture.rs:140-165`
- Test: `backend/crates/events/src/service/tests.rs`
- Test: `backend/crates/server/tests/facts.rs` (migration backfill verification)

**Interfaces:**
- Produces:
  - Migration `0059`: `content.items.{completion_policy, completion_min_score}`, recreated `content.item_list` with `completion_policy, completion_min_score`, `content.facts.{completed_at, completed_announced_at}` with updated CHECK constraint, view `content.fact_list`
  - `events::Event::ActivityCompleted { course_id: Uuid, item_id: Uuid, student_id: Uuid }` (`kind() == "activity.completed"`, `version() == 1`, payload `{"course_id", "item_id", "student_id"}`)

- [ ] **Step 1: Write failing tests in `events/src/service/tests.rs` and `server/tests/architecture.rs`**

Add a test `activity_completed_event_shape` in `events/src/service/tests.rs` checking `kind() == "activity.completed"`, `version() == 1`, and JSON payload keys.

- [ ] **Step 2: Run test to verify it fails**

Run: `CARGO_BUILD_JOBS=2 cargo test -p events activity_completed_event_shape`
Expected: FAIL (`Event::ActivityCompleted` does not exist).

- [ ] **Step 3: Write `backend/migrations/0059_item_completion_policy.sql`, add `Event::ActivityCompleted`, and register `"content.fact_list"` in `architecture.rs`**

In `0059_item_completion_policy.sql`:
1. `DROP VIEW content.assignment_list;` and `DROP VIEW content.item_list;`.
2. Add `completion_policy text NOT NULL DEFAULT 'marked'` and `completion_min_score numeric(6,2)` to `content.items`; backfill `'marked'` for `kind = 'resource'`, `'graded'` for `id IN (SELECT item_id FROM content.assignments) AND type = 'no_submission'`, `'submitted'` for remaining `'assignment'` rows; add CHECK constraints `items_completion_policy_check` and `items_completion_min_score_check`.
3. Recreate `content.item_list` (adding `completion_policy, completion_min_score`) and `content.assignment_list`.
4. Add `completed_at timestamptz` and `completed_announced_at timestamptz` to `content.facts`; drop and recreate `facts_check` to include `completed_at IS NOT NULL OR completed_announced_at IS NOT NULL`; backfill `completed_at = COALESCE(marked_at, submitted_at, now())` where the backfilled policy is met, and set `completed_announced_at = completed_at` only where the item, module, parent module, and regular course (`status IN ('published', 'archived')`) are visible.
5. Create `content.fact_list` (`SELECT item_id, student_id, submitted_at, published_score, marked_at, completed_at FROM content.facts;`) and add `"content.fact_list"` to `DECLARED_VIEWS` in `server/tests/architecture.rs`.

- [ ] **Step 4: Run tests and migration check**

Run: `CARGO_BUILD_JOBS=2 cargo test -p events` and `CARGO_BUILD_JOBS=2 cargo test -p server --test architecture`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/migrations/0059_item_completion_policy.sql backend/crates/events backend/crates/server/tests/architecture.rs
git commit -m "feat(db,events): item completion policy schema, fact_list view, ActivityCompleted event (ADR-0099)"
```

---

### Task 3: `api-types` `CompletionPolicyDto` and item DTO fields

**Files:**
- Modify: `backend/crates/api-types/src/lib.rs:640-720,860-935`
- Test: `backend/crates/api-types/src/content_tests.rs`

**Interfaces:**
- Produces:
  - `api_types::CompletionPolicyKind` (`None`, `Marked`, `Submitted`, `Graded`, `ScoreAtLeast` serialized lowercase snake_case)
  - `api_types::CompletionPolicyDto { pub kind: CompletionPolicyKind, #[serde(default, skip_serializing_if = "Option::is_none")] pub points: Option<String> }`
  - `completion_policy: CompletionPolicyDto` on `Item` and `ItemSummary`
  - `completion_policy: Option<CompletionPolicyDto>` on `CreateItemRequest` and `UpdateItemRequest`

- [ ] **Step 1: Write failing serde tests in `api-types/src/content_tests.rs`**

Add `completion_policy_dto_roundtrips` verifying `{ "kind": "marked" }` omits `points` and `{ "kind": "score_at_least", "points": "80" }` preserves `points`.

- [ ] **Step 2: Run test to verify it fails**

Run: `CARGO_BUILD_JOBS=2 cargo test -p api-types completion_policy_dto_roundtrips`
Expected: FAIL (`CompletionPolicyDto` missing).

- [ ] **Step 3: Add `CompletionPolicyKind` and `CompletionPolicyDto` to `api-types/src/lib.rs` and wire into `Item`, `ItemSummary`, `CreateItemRequest`, `UpdateItemRequest`**

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p api-types`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/api-types
git commit -m "feat(api-types): add CompletionPolicyDto to item requests and responses (ADR-0099)"
```

---

### Task 4: `content` item completion policy storage, validation, `access_rule` guards, and generalized `mark_done`

**Files:**
- Modify: `backend/crates/learning/content/src/model.rs` (`Item`, `ItemSummary`, `ItemPatch`, `completion_policy: CompletionPolicy`)
- Modify: `backend/crates/learning/content/src/rules.rs:104-123` (module completion ignores `none` items)
- Modify: `backend/crates/learning/content/src/standing.rs:25-86,180-200` (filter tracked items in `Structure`, reject `Completed(Item)` targeting `none`)
- Modify: `backend/crates/learning/content/src/repo.rs` (`insert_item`, `find_item`, `update_item`, `copy_course`, `facts`, `mark_done`, `unmark_done`, `clear_source_facts`, `has_completed_rule_for_item`, item queries)
- Modify: `backend/crates/learning/content/src/service.rs` (`NewItemInput`, `begin_create_item`, `finish_create_item`, `begin_update_item`, `finish_update_item`, `mark_done`, `unmark_done`)
- Modify: `backend/crates/learning/content/src/routes.rs` (DTO mapping + `409` on policy `none` conflict)
- Modify: `backend/crates/learning/flows/src/items/service.rs` (`create_item`, `update_item` pass `completion_policy`)
- Test: `backend/crates/learning/content/src/rules/tests.rs`
- Test: `backend/crates/learning/content/src/service/tests.rs`

**Interfaces:**
- Consumes: `activity::CompletionPolicy`, `api_types::CompletionPolicyDto`
- Produces:
  - `content::Item.completion_policy: CompletionPolicy`
  - `content::ItemSummary.completion_policy: CompletionPolicy`
  - `content::ItemPatch.completion_policy: Option<CompletionPolicyInput>`
  - `content::ContentError::RuleDependsOnCompletion` (`409` when setting policy to `none` while an access rule targets `Completed(Item(id))`)
  - `content::repo::unmark_done` / `clear_source_facts` retaining rows where `completed_announced_at IS NOT NULL`

- [ ] **Step 1: Write failing tests in `content/src/rules/tests.rs` and `content/src/service/tests.rs`**

Add tests for:
1. `module_completion_ignores_none_policy_items` and `module_with_only_none_items_is_not_done` (Review Focus #4).
2. `create_and_update_item_validates_policy_capabilities_and_score_at_least` (rejects `submitted` on `lecture` with `422`, rejects `score_at_least` > `max_points` with `422`, rejects lowering `max_points` below stored `completion_min_score` with `422` — Review Focus #2).
3. `setting_policy_none_when_access_rule_waits_returns_409_and_rule_targeting_none_returns_422` (Review Focus #3).
4. `mark_done_allowed_on_assignment_with_marked_policy_and_refused_on_lecture_with_none_policy`.
5. `copy_course_content_copies_completion_policy_and_min_score`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p content`
Expected: FAIL (fields/rules not implemented yet).

- [ ] **Step 3: Implement policy parsing, persistence, `access_rule` guards, `mark_done` check, and `content.facts` row retention in `content` (plus `flows/src/items/service.rs` wiring)**

Key details:
- In `content/src/service.rs::mark_done`: check `row.item.completion_policy != CompletionPolicy::Marked` instead of `row.item.item_type.completion() != CompletionPolicy::Marked`.
- In `content/src/repo.rs::unmark_done` and `clear_source_facts`: delete only when `completed_announced_at IS NULL` (and other columns are NULL); otherwise `UPDATE` clearing only the target columns (`marked_at = NULL` / `submitted_at = NULL, published_score = NULL`).
- In `content/src/repo.rs::facts`: read `i.completion_policy` and `i.completion_min_score` (and `f.completed_at`) so `done_items` uses `policy.is_met(Progress { submitted, graded, marked, published_score })`.
- Update all `.sqlx` queries in `content` as needed (or prepare against dev Postgres in Task 6).

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p content`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/learning/content backend/crates/learning/flows/src/items
git commit -m "feat(content): per-item completion policies, rule guards, and marked assignments (ADR-0099)"
```

---

### Task 5: Synchronous item completion evaluation, emit-once `activity.completed`, and `vumlo-cli facts rebuild`

**Files:**
- Modify: `backend/crates/learning/content/src/repo.rs` (`evaluate_item_completion`, `rebuild_item_completions`, `is_item_visible_to_students`)
- Modify: `backend/crates/learning/content/src/service.rs` (`evaluate_item_completion`, `rebuild_item_completions`, `mark_done`, `unmark_done`)
- Modify: `backend/crates/learning/content/src/lib.rs` (re-export `evaluate_item_completion`, `rebuild_item_completions`, `ItemCompletionOutcome`)
- Modify: `backend/crates/learning/flows/src/facts/service.rs` (`sync_pair`, `rebuild_facts`)
- Test: `backend/crates/server/tests/facts.rs`

**Interfaces:**
- Consumes: `events::Event::ActivityCompleted`, `content::evaluate_item_completion`
- Produces:
  - `pub struct content::ItemCompletionOutcome { pub completed: bool, pub newly_announced: bool }`
  - `pub async fn content::evaluate_item_completion(conn: &mut PgConnection, item_id: Uuid, student_id: Uuid) -> Result<ItemCompletionOutcome, ContentError>`:
    1. Reads item `(course_id, completion_policy, completion_min_score)` + fact row `(submitted_at, published_score, marked_at, completed_at, completed_announced_at)` + visibility (`course.kind = 'regular' AND course.status = 'published'` and item, module, parent module all `published` with `publish_at IS NULL OR publish_at <= now()`) + active student check (`teaching.effective_members` where `role = 'student'`).
    2. Evaluates `now_met = policy.is_met(progress)`.
    3. If `now_met`: sets `completed_at = COALESCE(completed_at, now())`; if `completed_announced_at IS NULL && visible && active_student`, sets `completed_announced_at = now()` and emits `Event::ActivityCompleted { course_id, item_id, student_id }`.
    4. If `!now_met`: sets `completed_at = NULL`, keeps `completed_announced_at` untouched (deletes row only if all 5 nullable columns are NULL).
  - `pub async fn content::rebuild_item_completions(conn: &mut PgConnection, scope: &FactScope) -> Result<(), ContentError>`: recomputes `completed_at` and silently stamps `completed_announced_at = COALESCE(completed_announced_at, completed_at)` without emitting events.

- [ ] **Step 1: Write failing integration tests in `backend/crates/server/tests/facts.rs`**

Add tests:
1. `mark_unmark_remark_emits_activity_completed_only_once` (Review Focus #1).
2. `score_at_least_grade_retract_re_locks_and_clears_completed_at_without_re_emitting` (Review Focus #5).
3. `draft_or_future_item_grade_does_not_emit_activity_completed` (Review Focus #5).
4. `rebuild_facts_restores_completed_at_without_emitting_events`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `CARGO_BUILD_JOBS=2 cargo test -p server --test facts`
Expected: FAIL (`activity.completed` not emitted / `completed_at` not updated).

- [ ] **Step 3: Implement `evaluate_item_completion`, `rebuild_item_completions`, call from `content::service::{mark_done, unmark_done}` and `learning::facts::{sync_pair, rebuild_facts}`**

Note: Check `learning/content/Cargo.toml` and `content/src/repo.rs` to ensure reading `teaching.course_list`, `teaching.effective_members` uses only declared views in `DECLARED_VIEWS`. Also ensure `learning::items::update_item` / `publish_item` / `publish_module` handle immediate visibility? Wait: full `CourseProgressRecheck` for teacher edits arrives in Stage 2; in Stage 1, sync evaluation runs on `mark_done`, `unmark_done`, `submission.submitted`, and `grade.publication_changed` (and `vumlo-cli facts rebuild`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `CARGO_BUILD_JOBS=2 cargo test -p server --test facts`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add backend/crates/learning/content backend/crates/learning/flows/src/facts backend/crates/server/tests/facts.rs
git commit -m "feat(content,learning): evaluate item completion and emit ActivityCompleted once (ADR-0099)"
```

---

### Task 6: Stage 1 Verification Gate (SQLx offline metadata + workspace checks)

**Files:**
- Modify: `backend/.sqlx/*` (regenerated via `cargo sqlx prepare`)

- [ ] **Step 1: Regenerate `.sqlx` metadata and verify offline build**

Run (from `backend/` with dev Postgres up and `DATABASE_URL` set):
- `CARGO_BUILD_JOBS=2 cargo sqlx prepare --workspace -- --all-targets`
- `CARGO_BUILD_JOBS=2 cargo sqlx prepare --workspace --check -- --all-targets`
- `CARGO_BUILD_JOBS=2 cargo sqlx prepare --workspace --check -- --all-targets --all-features`
- `CARGO_BUILD_JOBS=2 SQLX_OFFLINE=true cargo check --workspace --all-targets --all-features`
- `CARGO_BUILD_JOBS=2 cargo test -p activity --no-run`
- `CARGO_BUILD_JOBS=2 cargo test -p content --no-run`
- `CARGO_BUILD_JOBS=2 cargo test -p learning --no-run`
- `CARGO_BUILD_JOBS=2 cargo test -p server --test architecture --test authorization --test content --test facts`
- `CARGO_BUILD_JOBS=2 cargo clippy --workspace --all-targets --all-features -- -D warnings`

Expected: All pass with 0 warnings/failures.

- [ ] **Step 2: Commit updated `.sqlx` metadata**

```bash
git add backend/.sqlx
git commit -m "chore(sqlx): update offline query metadata for ADR-0099 stage 1"
```
