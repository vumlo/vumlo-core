# Final Grades Stage 4: Web & Desktop UI, Mocks, Translations, and E2E Tests Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Teachers configure grading periods, review system suggestions alongside unpublished-draft warnings, enter/apply/publish final grades inside `/course/grades`, and students view published final grades on `/course/grades` and `/grades`, with full `en`/`uk` i18n, MSW mocks, and Playwright coverage.

**Architecture:** Regenerate `web/src/lib/api/schema.d.ts` from `web/openapi.json`, add typed hooks in `web/src/lib/api/hooks/finalGrades.ts`, extend `Gradebook.tsx` with a `"final"` mode (`FinalGradesBoard.tsx` + `FinalPeriodsDialog.tsx`) gated by `can.manage_final_grades` and `can.view_grades`, render published final-grade summaries in `StudentCourseGrades.tsx` and `StudentGrades.tsx`, and cover everything in `en.ts`/`uk.ts`, MSW mock handlers, Playwright `e2e/final-grades.spec.ts`, and `CHANGELOG.md`.

**Tech Stack:** TypeScript, Next.js (App Router, static export compatible), React, CSS Modules, MSW, Playwright.

**Spec:** `docs/superpowers/specs/2026-12-07-final-grades-design.md` (ADR-0100, Stage 4 of 4; branch `feat/final-grades-web` stacked on `feat/final-grades-plugins`).

## Global Constraints

- Static export compatibility (ADR-0057): keep all course routes on `/course/grades?id=<courseId>` (no new dynamic path segments).
- Every user-visible string lives in both `web/src/lib/i18n/en.ts` and `web/src/lib/i18n/uk.ts` (typed catalogue, ADR-0043). Status labels: `not_attested` (`"Not attested"` / `"н/а"`), `exempt` (`"Exempt"` / `"звільнено"`), `passed` (`"Passed"` / `"зараховано"`), `failed` (`"Failed"` / `"не зараховано"`).
- Respect server `can` flags (`can.manage_final_grades`, `can.view_grades`) rather than duplicating role checks on the client. Assistants and archived courses see the board read-only.
- Student views (`StudentCourseGrades`, `StudentGrades`) render **published** final grades only and never show draft values.
- Verify with `npm run gen:api`, `npm run typecheck`, `npm run lint`, `npm run build`, and `npm run test:e2e`.

## Review Focus

1. **`Gradebook.tsx` exposes `"Final grades"` mode on both `twelve` and `hundred` scales (including for read-only assistants):** On `twelve`, `Structure` remains hidden while `Grade | Final grades` stays available (pinned in Task 2 & Task 4).
2. **`FinalGradesBoard` surfaces `unpublished_drafts` warning clearly and defaults `Apply suggested` to `overwrite: false`:** Prevents silently clobbering manual teacher edits or publishing stale suggestions without notice (pinned in Task 2 & Task 4).
3. **`Twelve` scale input validates integer `1..=12` (no `0` or decimals) and offers status picker (`not_attested`, `exempt`, `passed`, `failed`):** Displays inline field errors from `422` responses (pinned in Task 2 & Task 4).
4. **Student views (`/course/grades` and `/grades`) hide final-grade cards when 0 published final grades exist and never show draft values:** Verified across active and former/draft states (pinned in Task 3 & Task 4).
5. **Static desktop export (`npm run build`) and `npm run lint` pass cleanly with all i18n keys matched:** Zero missing/unused keys or disallowed color tokens (pinned in Task 1 & Task 4).

---

### Task 1: Regenerate `schema.d.ts`, add `hooks/finalGrades.ts`, and add `en`/`uk` i18n strings

**Files:**
- Modify: `web/src/lib/api/schema.d.ts` (via `npm run gen:api`)
- Create: `web/src/lib/api/hooks/finalGrades.ts` (`useFinalGradeBoard`, `useFinalGradePeriods`, `useCreateFinalPeriod`, `useApplyFinalPeriodPreset`, `useUpdateFinalPeriod`, `useReorderFinalPeriods`, `useDeleteFinalPeriod`, `useSaveFinalGradeDraft`, `useApplySuggestedFinalGrades`, `usePublishFinalGrades`, `useFinalGradeHistory`, `useMyCourseFinalGrades`, `useMyFinalGrades`)
- Modify: `web/src/lib/i18n/{en,uk}.ts` (final grades mode, presets, period settings, statuses, suggestions, unpublished draft warnings, apply/publish/history, student summaries)

**Interfaces:**
- Consumes: `web/openapi.json`
- Produces: typed hooks in `web/src/lib/api/hooks/finalGrades.ts` and `fg.*` i18n keys in `en.ts`/`uk.ts`.

- [ ] **Step 1: Run `npm run gen:api` in `web/`**

Run: `cd web && npm run gen:api`
Expected: `src/lib/api/schema.d.ts` updated with `CourseCan.manage_final_grades` and all final-grade DTOs.

- [ ] **Step 2: Create `web/src/lib/api/hooks/finalGrades.ts` and add `en.ts`/`uk.ts` keys**

Invalidate `final-grades` board, periods, `my-final-grades`, and `/me/final-grades` queries appropriately on mutations.

- [ ] **Step 3: Run `npm run typecheck` in `web/`**

Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add web/src/lib/api web/src/lib/i18n
git commit -m "feat(web): final grades API hooks and i18n strings (ADR-0100)"
```

---

### Task 2: Staff UI — `"Final grades"` mode in `Gradebook.tsx`, `FinalGradesBoard`, and `FinalPeriodsDialog`

**Files:**
- Modify: `web/src/components/course/Gradebook.tsx` (add `"final"` to `mode` state: `"grade" | "structure" | "final"`; show mode switcher whenever `can.grade || can.manage_final_grades || can.view_grades` so `twelve` scale and read-only viewers/assistants can switch to `Final grades`, hiding `Structure` when `!can.grade || layout == null`)
- Create: `web/src/components/course/FinalGradesBoard.tsx` & `FinalGradesBoard.module.css`
- Create: `web/src/components/course/FinalPeriodsDialog.tsx` (create/edit/reorder/delete periods, `whole_course` / `modules` / `periods` rollup pickers, 1-click preset buttons when 0 periods exist)

**Interfaces:**
- Consumes: `useFinalGradeBoard`, `useApplyFinalPeriodPreset`, `useSaveFinalGradeDraft`, `useApplySuggestedFinalGrades`, `usePublishFinalGrades`, `useFinalGradeHistory`, `useContentTree`, `useCoursePeople`, `useCourseAccess` (`can.manage_final_grades`)

- [ ] **Step 1: Build `FinalPeriodsDialog.tsx` and empty-state preset panel**

Include:
- When `periods.length === 0` and `can.manage_final_grades`: 1-click buttons for `"Semester 1, Semester 2 & Year"` (`school_year`) and `"Single final"` (`single_final`), plus `"Custom period"`.
- Period editor validating `modules` (`content.modules` top-level list) vs `periods` (only `whole_course`/`modules` periods selectable as rollup sources), surfacing `409` delete errors cleanly.

- [ ] **Step 2: Build `FinalGradesBoard.tsx` and wire `"final"` mode in `Gradebook.tsx`**

Include:
- Search `q` and group filter matching `Gradebook.tsx`, active students + read-only former students.
- Each `(student, period)` cell shows published value (score or status pill), unpublished draft badge, live suggestion chip (`Suggested: 10 (9.50)`), amber warning when `unpublished_drafts > 0` (Review Focus #2), and inline editor (score or status + comment) gated by `can.manage_final_grades` (Review Focus #1 & #3).
- Toolbar `"Apply suggested"` (checkbox/choice for `overwrite: false` default vs `true`) and `"Publish drafts"` with `ConfirmDialog`, plus per-cell `"History"` drawer/popover.

- [ ] **Step 3: Run `npm run typecheck` and `npm run lint` in `web/`**

Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add web/src/components/course/Gradebook.tsx web/src/components/course/FinalGradesBoard* web/src/components/course/FinalPeriodsDialog*
git commit -m "feat(web): add Final grades mode, period settings, and suggestion board to Gradebook (ADR-0100)"
```

---

### Task 3: Student UI — `StudentCourseGrades.tsx` and `StudentGrades.tsx`

**Files:**
- Modify: `web/src/components/course/StudentCourseGrades.tsx` (fetch `useMyCourseFinalGrades(courseId)` and render published final grades strip above assignment grades when `items.length > 0`)
- Modify: `web/src/components/StudentGrades.tsx` (fetch `useMyFinalGrades()` and display published final-grade pills on each course card under the selected term)

**Interfaces:**
- Consumes: `useMyCourseFinalGrades`, `useMyFinalGrades`

- [ ] **Step 1: Update `StudentCourseGrades.tsx` and `StudentGrades.tsx`**

Render numeric scores or localized status pills (`not_attested`, `exempt`, `passed`, `failed`) plus optional teacher comment; hide the section when 0 published final grades exist (Review Focus #4).

- [ ] **Step 2: Run `npm run typecheck` and `npm run build` in `web/`**

Expected: PASS.

- [ ] **Step 3: Commit**

```bash
git add web/src/components/course/StudentCourseGrades.tsx web/src/components/StudentGrades.tsx
git commit -m "feat(web): display published final grades on student course and overview grade pages (ADR-0100)"
```

---

### Task 4: MSW mocks, Playwright `e2e/final-grades.spec.ts`, `CHANGELOG.md`, and docs update

**Files:**
- Modify: `web/src/mocks/seed.ts` & `web/src/mocks/logic.ts` (seed default periods + suggestion calculation matching `suggest.rs`)
- Modify: `web/src/mocks/handlers/work.ts` (or new `web/src/mocks/handlers/finalGrades.ts` wired into `handlers.ts`)
- Create: `web/e2e/final-grades.spec.ts`
- Modify: `CHANGELOG.md` (add ADR-0100 `[Unreleased]` notes)
- Modify: `docs/decisions/in-progress.md` / `docs/decisions/done.md` & `docs/superpowers/roadmap-0.9.0.md` (move ADR-0100 from `in-progress.md` to `done.md` when Stage 4 completes)

- [ ] **Step 1: Implement MSW seed/logic/handlers for all final-grade endpoints**

Mirror `twelve`/`hundred` validation, draft/published separation, presets, `apply-suggested` (`overwrite: false`), `publish`, and student read filtering.

- [ ] **Step 2: Write `web/e2e/final-grades.spec.ts`**

Test Review Focus #1–#4:
1. Teacher opens `/course/grades`, switches to `Final grades`, sets up periods (or uses preset), sees live suggestions and unpublished-draft warning, applies suggestions (`overwrite: false` preserves manual edits), enters a special status (`exempt` / `not_attested`), publishes, and checks history.
2. Assistant sees `Final grades` read-only (no edit/apply/publish controls).
3. Student visits `/course/grades` and `/grades`, sees published final grades (and never unpublished drafts).

- [ ] **Step 3: Run full web verification gate**

Run (from `web/`):
- `npm run typecheck`
- `npm run lint`
- `npm run build`
- `npm run test:e2e -- e2e/final-grades.spec.ts` (and `e2e/gradebook.spec.ts` / `e2e/grading.spec.ts` to confirm zero regressions)
Expected: PASS.

- [ ] **Step 4: Update `CHANGELOG.md` and ADR/roadmap docs, then commit**

```bash
git add web/src/mocks web/e2e/final-grades.spec.ts CHANGELOG.md docs/decisions docs/superpowers/roadmap-0.9.0.md
git commit -m "test(web): add MSW mocks, Playwright final-grades specs, changelog, and ADR-0100 docs"
```
