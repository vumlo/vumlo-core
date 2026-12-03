"use client";

import { Icon } from "@/components/Icon";
import { errorText } from "@/lib/api/client";
import { useMarkDone } from "@/lib/api/hooks/content";
import type { Item } from "@/lib/api/types";
import { isDone } from "@/lib/course";
import { useT } from "@/lib/i18n";

/**
 * A student's own mark that an item (lecture, file, or marked assignment) is done (ADR-0092, ADR-0099).
 * Staff, items without a standing, and items whose completion policy is not `marked` render nothing.
 */
export function DoneButton({ item, courseId }: { item: Item; courseId: string }) {
  const t = useT();
  const mark = useMarkDone(courseId);
  if (!item.standing || item.completion_policy.kind !== "marked") return null;
  const done = isDone(item);
  return (
    <div style={{ marginTop: 32 }}>
      <button type="button" className={done ? "btn btn-outline" : "btn btn-primary"} aria-pressed={done} disabled={mark.pending} onClick={() => void mark.run(item.id, !done)}>
        {done && <Icon name="check" size={16} strokeWidth={2.4} />}
        {done ? t("done.marked") : t("done.mark")}
      </button>
      {mark.error && <p role="alert" className="alert alert-danger" style={{ marginTop: 12 }}>{errorText(mark.error)}</p>}
    </div>
  );
}
