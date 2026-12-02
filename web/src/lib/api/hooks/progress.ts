"use client";

import { api } from "../client";
import { invalidate, useMutation, useQuery } from "../../query";
import type {
  CompletionSettingsDto,
  CourseProgressMatrix,
  MyProgress,
  ProgressFilterStatus,
  UpdateCompletionSettingsRequest,
} from "../types";

/** Course completion mode (`all_tracked`, `all_tracked_and_pass_mark`, or `off`) (ADR-0099). */
export function useCompletionSettings(courseId: string | null, enabled = true) {
  const path = `/courses/${courseId}/completion-settings`;
  return useQuery<CompletionSettingsDto>(courseId && enabled ? path : null, () => api.get<CompletionSettingsDto>(path));
}

/** Updates the course completion mode; invalidates settings, progress views, and course cards. */
export function useUpdateCompletionSettings(courseId: string) {
  return useMutation(async (settings: UpdateCompletionSettingsRequest) => {
    const r = await api.put<CompletionSettingsDto>(`/courses/${courseId}/completion-settings`, settings);
    invalidate(`/courses/${courseId}`);
    invalidate("/me/");
    return r;
  });
}

/** Active student's own course progress (ADR-0099). Pass `enabled: false` on staff views to avoid 403s. */
export function useMyProgress(courseId: string | null, options?: { enabled?: boolean }) {
  const enabled = options?.enabled ?? true;
  const path = `/courses/${courseId}/my-progress`;
  return useQuery<MyProgress>(courseId && enabled ? path : null, () => api.get<MyProgress>(path));
}

/** Staff Students × Tracked Items progress matrix with optional search and status filter (ADR-0099). */
export function useCourseProgress(
  courseId: string | null,
  params?: { q?: string; status?: ProgressFilterStatus },
  options?: { enabled?: boolean },
) {
  const enabled = options?.enabled ?? true;
  const search = new URLSearchParams();
  const q = params?.q?.trim();
  if (q) search.set("q", q);
  if (params?.status && params.status !== "all") search.set("status", params.status);
  const qs = search.toString();
  const path = `/courses/${courseId}/progress${qs ? `?${qs}` : ""}`;
  return useQuery<CourseProgressMatrix>(courseId && enabled ? path : null, () => api.get<CourseProgressMatrix>(path));
}
