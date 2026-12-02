import type { CompletionPolicyDto, Course } from "@/lib/api/types";
import { translate } from "@/lib/i18n/core";
import { wholePoints } from "@/lib/points";

/** Concise completion requirement hint for an item; `null` when untracked (`none`). */
export function completionHint(policy: CompletionPolicyDto): string | null {
  switch (policy.kind) {
    case "none":
      return null;
    case "marked":
      return translate("progress.req.marked");
    case "submitted":
      return translate("progress.req.submitted");
    case "graded":
      return translate("progress.req.graded");
    case "score_at_least":
      return translate("progress.req.scoreAtLeast", { points: wholePoints(policy.points ?? "0") });
  }
}

/** Only active students on regular published/archived courses may read `GET /my-progress` (ADR-0099). */
export function canReadMyProgress(
  course: Pick<Course, "kind" | "status"> | undefined,
  staff: boolean,
  accessLoading: boolean,
): boolean {
  if (accessLoading || staff || !course) return false;
  return course.kind === "regular" && (course.status === "published" || course.status === "archived");
}
