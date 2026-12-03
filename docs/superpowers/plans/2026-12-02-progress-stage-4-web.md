# Progress Stage 4: Web & Desktop UI, Mocks, Translations, and E2E Tests Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Teachers can configure item completion policies and course completion modes in the authoring UI, students see their course progress bar, item requirement hints, and `DoneButton` on any `marked` item, and staff can inspect student progress in a dedicated filterable "Progress" tab (`/course/progress?id=...`).

**Architecture:** Regenerate `web/src/lib/api/schema.d.ts` from `web/openapi.json`, add typed progress hooks (`web/src/lib/api/hooks/progress.ts`), add a shared `CompletionPolicyField` for resource and assignment editors, add course completion mode settings to `CourseSettings.tsx`, update `CourseHeader.tsx` / `StudentContent.tsx` / `DoneButton.tsx`, add the query-string route `web/src/app/course/progress/page.tsx` + `CourseProgress.tsx` (matching ADR-0057 for Tauri static export), and cover everything in `en.ts`/`uk.ts`, MSW mocks, and Playwright `e2e/progress.spec.ts`.

**Tech Stack:** TypeScript, Next.js (App Router, static export compatible), React, CSS Modules, MSW, Playwright.

**Spec:** `docs/superpowers/specs/2026-12-02-progress-completion-design.md` (ADR-0099, Stage 4 of 4; branch `feat/progress-web` stacked on `feat/progress-plugins`).

## Global Constraints

- Query-string routes only for course pages (`/course/progress?id=...`, ADR-0057) so `next build` static export works for both web and desktop (`desktop/`).
- Every user-visible string lives in both `web/src/lib/i18n/en.ts` and `web/src/lib/i18n/uk.ts` (typed catalogue, ADR-0043).
- Respect server `can` flags (`can.manage_progress`, `can.view_grades`) rather than duplicating role checks on the client.
- No `draft_*` grade fields or draft completion leaks in student views; hide student progress UI completely when `mode === "off"`.
- Verify with `pnpm gen:api`, `pnpm typecheck`, `pnpm build`, and `pnpm test:e2e` (Playwright).

## Review Focus

1. **`CourseSettings` disables `all_tracked_and_pass_mark` when `pass_mark` is unset or scale is `twelve`:** Shows an inline explanation rather than allowing a broken selection; clearing `pass_mark` in `GradebookStructure` while `all_tracked_and_pass_mark` is active surfaces the server `409` message clearly (pinned in Task 3 & Task 5).
2. **`DoneButton` renders on a graded assignment configured as `marked` and hides on a lecture configured as `none`:** Driven by `item.standing && item.completion_policy.kind === "marked"` (pinned in Task 4 & Task 5).
3. **Student progress bar hides when `mode === "off"`:** And displays `pass_mark` status when `mode === "all_tracked_and_pass_mark"` (pinned in Task 4 & Task 5).
4. **Staff "Progress" tab is hidden for students and visible for unit viewers with `view_grades`:** `/course/progress?id=...` loads cleanly and handles `mode === "off"` and search/status filters (pinned in Task 4 & Task 5).
5. **Static desktop export (`pnpm build`) succeeds with `/course/progress?id=...`:** Zero dynamic path segments added (pinned in Task 5).

---

### Task 1: Regenerate `schema.d.ts` and add `hooks/progress.ts` + item `completion_policy` hook types

**Files:**
- Modify: `web/src/lib/api/schema.d.ts` (via `pnpm gen:api`)
- Create: `web/src/lib/api/hooks/progress.ts` (`useCompletionSettings`, `useUpdateCompletionSettings`, `useMyProgress`, `useCourseProgress`)
- Modify: `web/src/lib/api/hooks/content.ts` (include `completion_policy` in `createItem` / `updateItem` payloads; invalidate `my-progress` and `progress` queries on `markDone`)
- Modify: `web/src/lib/routes.ts:5-8` (add `"progress"` to `CourseTab`)
- Modify: `web/src/lib/i18n/{en,uk}.ts` (all completion policy, course settings, student progress bar, and staff matrix messages)

**Interfaces:**
- Consumes: `web/openapi.json`
- Produces:
  - `CourseTab = "grades" | "people" | "progress" | "settings"`
  - `useCompletionSettings(courseId)`, `useUpdateCompletionSettings(courseId)`, `useMyProgress(courseId)`, `useCourseProgress(courseId, { q, status })`

- [ ] **Step 1: Run `pnpm gen:api` in `web/`**

Run: `cd web && pnpm gen:api`
Expected: `src/lib/api/schema.d.ts` updated with `CompletionPolicyDto`, `CourseCan.manage_progress`, `MyProgress`, `CourseProgressMatrix`, `CompletionSettingsDto`.

- [ ] **Step 2: Add `"progress"` to `CourseTab`, create `hooks/progress.ts`, update `hooks/content.ts`, and add `en.ts`/`uk.ts` translation keys**

- [ ] **Step 3: Run typecheck to verify hook types and i18n keys compile**

Run: `cd web && pnpm typecheck`
Expected: PASS (no unused/missing keys).

- [ ] **Step 4: Commit**

```bash
git add web/src/lib/api web/src/lib/routes.ts web/src/lib/i18n
git commit -m "feat(web): progress API hooks, routes, and i18n strings (ADR-0099)"
```

---

### Task 2: Authoring UI — `CompletionPolicyField` across item editors

**Files:**
- Create: `web/src/components/author/CompletionPolicyField.tsx` (capability-filtered policy selector + `points` input when `score_at_least`)
- Modify: `web/src/components/author/LectureEditor.tsx`
- Modify: `web/src/components/author/FileItemEditor.tsx`
- Modify: `web/src/components/author/AssignmentSettings.tsx`
- Modify: `web/src/components/author/QuizBuilder.tsx`
- Modify: `web/src/components/author/FormBuilder.tsx`

**Interfaces:**
- Consumes: `Item.completion_policy`, `useUpdateItem`, `CompletionPolicyDto`
- Produces: `<CompletionPolicyField itemType={...} maxPoints={...} value={...} onChange={...} error={...} />`

- [ ] **Step 1: Inspect `LectureEditor.tsx`, `FileItemEditor.tsx`, `QuizBuilder.tsx`, `FormBuilder.tsx` save payloads and extract `CompletionPolicyField`**

Capability rules in `CompletionPolicyField`:
- `lecture`, `shared_file`: `none`, `marked`
- `no_submission`: `none`, `marked`, `graded`, `score_at_least`
- `text`, `file`, `form`, `quiz` (and fallback for graded assignments): `none`, `marked`, `submitted`, `graded`, `score_at_least`
- Show inline error on `completion_policy` (including `409` when an access rule depends on it) and `completion_policy.points`.

- [ ] **Step 2: Integrate `CompletionPolicyField` into all 5 item editors**

- [ ] **Step 3: Run `pnpm typecheck` in `web/`**

Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add web/src/components/author
git commit -m "feat(web): add completion policy picker to item editors (ADR-0099)"
```

---

### Task 3: Course Settings & Gradebook `pass_mark` error surface

**Files:**
- Modify: `web/src/components/course/CourseSettings.tsx` (add "Completion" section editable when `can.manage_progress` is true, disabling `all_tracked_and_pass_mark` with hint when `institution.grading_scale === "twelve"` or `gradebook` `pass_mark` is unset)
- Modify: `web/src/components/course/GradebookStructure.tsx` (surface `409` inline error clearly if teacher tries to clear `pass_mark` while `all_tracked_and_pass_mark` is active)

**Interfaces:**
- Consumes: `useCompletionSettings`, `useUpdateCompletionSettings`, `useGradebookStructure` (for `pass_mark`), `useInstitution` (for `grading_scale`), `can.manage_progress`

- [ ] **Step 1: Add the Completion section to `CourseSettings.tsx` and update `NAV`**

Include radio/select options for `all_tracked`, `all_tracked_and_pass_mark`, and `off`, disabling `all_tracked_and_pass_mark` when `grading_scale === "twelve"` or `pass_mark == null` (Review Focus #1).

- [ ] **Step 2: Ensure `GradebookStructure.tsx` surfaces any `409` error when saving settings without `pass_mark`**

- [ ] **Step 3: Run `pnpm typecheck` in `web/`**

Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add web/src/components/course/CourseSettings.tsx web/src/components/course/GradebookStructure.tsx
git commit -m "feat(web): add course completion settings and pass_mark conflict handling (ADR-0099)"
```

---

### Task 4: Student progress UI (`CourseHeader`, `StudentContent`, `DoneButton`) and Staff Progress Matrix (`/course/progress`)

**Files:**
- Modify: `web/src/components/course/CourseHeader.tsx` (add `"progress"` tab when `can.view_grades`; render student course progress bar & completion badge when `!staff && myProgress.data && myProgress.data.mode !== "off"`)
- Modify: `web/src/components/course/StudentContent.tsx` (show item completion requirement hint per item; show `Done` status consistently from `standing.done`)
- Modify: `web/src/components/item/DoneButton.tsx:14-27` (render whenever `item.standing && item.completion_policy.kind === "marked"`, allowing marked assignments and hiding on `none` lectures)
- Create: `web/src/components/course/CourseProgress.tsx` + `CourseProgress.module.css` (staff Students × Tracked Items matrix, search `q`, status filter `all|completed|in_progress|not_started`, `mode === "off"` empty/notice banner)
- Create: `web/src/app/course/progress/page.tsx` (query-string `?id=...` page wrapper using `useSearchParams` matching sibling `web/src/app/course/grades/page.tsx`)

**Interfaces:**
- Consumes: `useMyProgress`, `useCourseProgress`, `courseHref(courseId, "progress")`, `can.view_grades`

- [ ] **Step 1: Update `DoneButton.tsx`, `StudentContent.tsx`, and `CourseHeader.tsx`**

Verify Review Focus #2 (`DoneButton` uses `item.completion_policy.kind === "marked"`), #3 (progress bar hidden when `mode === "off"`), and #4 (`progress` tab visible when `can.view_grades`).

- [ ] **Step 2: Create `CourseProgress.tsx` and `web/src/app/course/progress/page.tsx`**

- [ ] **Step 3: Run `pnpm typecheck` and `pnpm build` in `web/`**

Expected: PASS (static export succeeds with `/course/progress`).

- [ ] **Step 4: Commit**

```bash
git add web/src/components/course web/src/components/item web/src/app/course/progress
git commit -m "feat(web): student progress bar, marked assignment button, and staff progress matrix (ADR-0099)"
```

---

### Task 5: MSW mock handlers, Playwright `e2e/progress.spec.ts`, and `CHANGELOG.md`

**Files:**
- Modify: `web/src/mocks/seed.ts` & `web/src/mocks/logic.ts` (seed `completion_policy` on items and course `completion_mode`)
- Modify: `web/src/mocks/handlers/core.ts` & `web/src/mocks/handlers/work.ts` (handlers for `completion-settings`, `my-progress`, `progress` matrix, `mark_done` on any `marked` item)
- Create: `web/e2e/progress.spec.ts`
- Modify: `CHANGELOG.md` (add ADR-0099 `[Unreleased]` notes)

- [ ] **Step 1: Update MSW seed, logic, and handlers so mock mode mirrors all backend completion rules**

- [ ] **Step 2: Write `web/e2e/progress.spec.ts` covering Review Focus #1–#4**

1. Teacher edits item policy (including setting a graded assignment to `marked` and a lecture to `none`), configures `CourseSettings` (verifying `all_tracked_and_pass_mark` disabled until `pass_mark` is set), and views `/course/progress` matrix with search & status filters.
2. Student sees progress bar in `CourseHeader`, sees `DoneButton` on the `marked` assignment and NOT on the `none` lecture, completes items, and sees progress reach 100% / completed badge (and bar hidden when teacher switches mode to `off`).

- [ ] **Step 3: Run full web verification gate**

Run (from `web/`):
- `pnpm typecheck`
- `pnpm build`
- `pnpm test:e2e e2e/progress.spec.ts` (and full `pnpm test:e2e` to confirm no regressions in `e2e/grading.spec.ts` / `e2e/courses.spec.ts`)

Expected: PASS.

- [ ] **Step 4: Update `CHANGELOG.md` and commit**

```bash
git add web/src/mocks web/e2e/progress.spec.ts CHANGELOG.md
git commit -m "test(web): add MSW mocks, Playwright e2e/progress.spec.ts, and changelog for ADR-0099"
```
