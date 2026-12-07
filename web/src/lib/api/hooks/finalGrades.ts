"use client";

import { api } from "../client";
import { invalidate, useMutation, useQuery } from "../../query";
import type {
  ApplyPeriodPresetRequest,
  ApplySuggestedRequest,
  ApplySuggestedResponse,
  CreatePeriodRequest,
  FinalGradeBoardResponse,
  FinalGradeCellDto,
  FinalGradeHistoryEntryDto,
  GradingPeriodDto,
  MyCourseFinalGradesResponse,
  MyFinalGradesResponse,
  PeriodPresetKind,
  PublishFinalGradesRequest,
  PublishGradesResponse,
  ReorderPeriodsRequest,
  SaveFinalGradeRequest,
  UpdatePeriodRequest,
} from "../types";
import { fetchAll } from "./util";

/** Invalidates course final-grade queries and cross-course student summaries after a mutation. */
function touched(courseId: string) {
  invalidate(`/courses/${courseId}`);
  invalidate("/me/");
}

/**
 * Staff final-grades board with periods, suggestions, draft cells, and published cells (ADR-0100).
 * Loads all student pages automatically unless `cursor` or `limit` is explicitly provided.
 * Pass `options: { enabled: false }` on non-staff views to avoid 403s.
 */
export function useFinalGradeBoard(
  courseId: string | null,
  options?: { enabled?: boolean; cursor?: string; limit?: number },
) {
  const enabled = options?.enabled ?? true;
  const cursorParam = options?.cursor;
  const limitParam = options?.limit;
  const paged = cursorParam !== undefined || limitParam !== undefined;
  const search = new URLSearchParams();
  if (limitParam !== undefined) search.set("limit", String(limitParam));
  if (cursorParam !== undefined) search.set("cursor", cursorParam);
  const qs = search.toString();
  const basePath = `/courses/${courseId}/final-grades`;
  const key = courseId && enabled ? (qs ? `${basePath}?${qs}` : basePath) : null;

  return useQuery<FinalGradeBoardResponse>(key, async () => {
    if (paged) {
      return api.get<FinalGradeBoardResponse>(`${basePath}${qs ? `?${qs}` : ""}`);
    }
    const first = await api.get<FinalGradeBoardResponse>(`${basePath}?limit=100`);
    let cursor = first.next_cursor ?? null;
    const rows = [...first.rows];
    while (cursor) {
      const page = await api.get<FinalGradeBoardResponse>(`${basePath}?limit=100&cursor=${encodeURIComponent(cursor)}`);
      rows.push(...page.rows);
      cursor = page.next_cursor ?? null;
    }
    return { ...first, rows, next_cursor: null };
  });
}

/** Grading periods for a course (ADR-0100). Staff only (`ViewFinalGrades`). */
export function useFinalGradePeriods(courseId: string | null, options?: { enabled?: boolean }) {
  const enabled = options?.enabled ?? true;
  const path = `/courses/${courseId}/final-grades/periods`;
  return useQuery<GradingPeriodDto[]>(courseId && enabled ? path : null, () => api.get<GradingPeriodDto[]>(path));
}

/** Creates a custom grading period (`whole_course`, `modules`, or `periods`) in a course (ADR-0100). */
export function useCreateFinalPeriod(courseId: string) {
  return useMutation(async (input: CreatePeriodRequest) => {
    const r = await api.post<GradingPeriodDto>(`/courses/${courseId}/final-grades/periods`, input);
    touched(courseId);
    return r;
  });
}

/** Applies a built-in grading period preset (`school_year` or `single_final`) when a course has 0 periods (ADR-0100). */
export function useApplyFinalPeriodPreset(courseId: string) {
  return useMutation(async (input: PeriodPresetKind | ApplyPeriodPresetRequest) => {
    const body: ApplyPeriodPresetRequest = typeof input === "string" ? { preset: input } : input;
    const r = await api.post<GradingPeriodDto[]>(`/courses/${courseId}/final-grades/periods/preset`, body);
    touched(courseId);
    return r;
  });
}

/** Updates a grading period's title, source scope, or position (ADR-0100). */
export function useUpdateFinalPeriod(courseId: string) {
  return useMutation(async (periodId: string, patch: UpdatePeriodRequest) => {
    const r = await api.patch<GradingPeriodDto>(`/courses/${courseId}/final-grades/periods/${periodId}`, patch);
    touched(courseId);
    return r;
  });
}

/** Reorders all grading periods of a course in a single transaction (ADR-0100). */
export function useReorderFinalPeriods(courseId: string) {
  return useMutation(async (periodIds: string[]) => {
    const body: ReorderPeriodsRequest = { period_ids: periodIds };
    const r = await api.put<GradingPeriodDto[]>(`/courses/${courseId}/final-grades/periods/order`, body);
    touched(courseId);
    return r;
  });
}

/** Deletes an empty, unreferenced grading period (ADR-0100). */
export function useDeleteFinalPeriod(courseId: string) {
  return useMutation(async (periodId: string) => {
    await api.delete(`/courses/${courseId}/final-grades/periods/${periodId}`);
    touched(courseId);
    return true as const;
  });
}

/** Saves or clears a draft final grade for one active student in one period (ADR-0100). */
export function useSaveFinalGradeDraft(courseId: string) {
  return useMutation(async (periodId: string, studentId: string, input: SaveFinalGradeRequest) => {
    const r = await api.put<FinalGradeCellDto>(
      `/courses/${courseId}/final-grades/periods/${periodId}/students/${studentId}`,
      input,
    );
    touched(courseId);
    return r;
  });
}

/** Bulk-applies system suggestions into draft cells for one period (ADR-0100). */
export function useApplySuggestedFinalGrades(courseId: string) {
  return useMutation(async (periodId: string, input: ApplySuggestedRequest = {}) => {
    const r = await api.post<ApplySuggestedResponse>(
      `/courses/${courseId}/final-grades/periods/${periodId}/apply-suggested`,
      input,
    );
    touched(courseId);
    return r;
  });
}

/** Publishes draft final grades for one period, making them visible to students and exports (ADR-0100). */
export function usePublishFinalGrades(courseId: string) {
  return useMutation(async (periodId: string, input: PublishFinalGradesRequest = {}) => {
    const r = await api.post<PublishGradesResponse>(
      `/courses/${courseId}/final-grades/periods/${periodId}/publish`,
      input,
    );
    touched(courseId);
    return r;
  });
}

/** Immutable history entries for one `(period, student)` final grade, newest first (ADR-0100). */
export function useFinalGradeHistory(
  courseId: string | null,
  periodId: string | null,
  studentId: string | null,
  options?: { enabled?: boolean; limit?: number },
) {
  const enabled = options?.enabled ?? true;
  const limit = options?.limit;
  const basePath = `/courses/${courseId}/final-grades/periods/${periodId}/students/${studentId}/history`;
  const key =
    courseId && periodId && studentId && enabled
      ? limit !== undefined
        ? `${basePath}?limit=${limit}`
        : basePath
      : null;

  return useQuery<FinalGradeHistoryEntryDto[]>(key, async () => {
    if (limit !== undefined) {
      return (await api.get<{ items: FinalGradeHistoryEntryDto[] }>(`${basePath}?limit=${limit}`)).items;
    }
    return fetchAll<FinalGradeHistoryEntryDto>(basePath);
  });
}

/** Active or former student's published final grades in one course (ADR-0100). Pass `enabled: false` on staff views. */
export function useMyCourseFinalGrades(courseId: string | null, options?: { enabled?: boolean }) {
  const enabled = options?.enabled ?? true;
  const path = `/courses/${courseId}/my-final-grades`;
  return useQuery<MyCourseFinalGradesResponse>(courseId && enabled ? path : null, () =>
    api.get<MyCourseFinalGradesResponse>(path),
  );
}

/** Caller's published final grades across all open and former courses for `/grades` (ADR-0100). */
export function useMyFinalGrades(options?: { enabled?: boolean }) {
  const enabled = options?.enabled ?? true;
  const path = "/me/final-grades";
  return useQuery<MyFinalGradesResponse>(enabled ? path : null, () => api.get<MyFinalGradesResponse>(path));
}
