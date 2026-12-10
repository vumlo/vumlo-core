"use client";

import Link from "next/link";
import { useEffect, useState } from "react";
import { Icon } from "@/components/Icon";
import { LoadFailed, NotFoundScreen } from "@/components/StateScreen";
import { StatusPill } from "@/components/StatusPill";
import { errorText } from "@/lib/api/client";
import { useCourseProgress } from "@/lib/api/hooks/progress";
import type { CourseProgressMatrix, ProgressCell, ProgressFilterStatus } from "@/lib/api/types";
import { typeLabel } from "@/lib/course";
import { dayLabel, initials } from "@/lib/format";
import { useT } from "@/lib/i18n";
import type { MessageKey } from "@/lib/i18n/core";
import { wholePoints } from "@/lib/points";
import { courseHref, itemHref } from "@/lib/routes";
import { completionHint } from "./completion";
import { CourseHeader } from "./CourseHeader";
import s from "./CourseProgress.module.css";
import { useCourseAccess } from "./useCourseAccess";

const FILTERS: readonly { value: ProgressFilterStatus; label: MessageKey }[] = [
  { value: "all", label: "pm.filter.all" },
  { value: "completed", label: "pm.filter.completed" },
  { value: "in_progress", label: "pm.filter.inProgress" },
  { value: "not_started", label: "pm.filter.notStarted" },
];

function itemTypeLabel(type: string, t: ReturnType<typeof useT>): string {
  if (type === "lecture") return t("row.lecture");
  if (type === "shared_file") return t("row.file");
  if (type === "link") return t("row.link");
  return typeLabel(type);
}

function studentStatus(completed: boolean, count: number): { label: MessageKey; tone: "ok" | "accent" | "plain" } {
  if (completed) return { label: "pm.studentCompleted", tone: "ok" };
  if (count > 0) return { label: "pm.studentInProgress", tone: "accent" };
  return { label: "pm.studentNotStarted", tone: "plain" };
}

/** Staff Students × Tracked Items progress matrix (ADR-0099). */
export function CourseProgress({ courseId }: { courseId: string }) {
  const t = useT();
  const { can, settings, loading: accessLoading } = useCourseAccess(courseId);
  const [searchText, setSearchText] = useState("");
  const [q, setQ] = useState("");
  const [status, setStatus] = useState<ProgressFilterStatus>("all");

  useEffect(() => {
    const timer = setTimeout(() => setQ(searchText.trim()), 200);
    return () => clearTimeout(timer);
  }, [searchText]);

  const canView = !accessLoading && can.view_grades;
  const isFiltered = q !== "" || status !== "all";
  const overview = useCourseProgress(courseId, undefined, { enabled: canView });
  const filtered = useCourseProgress(courseId, { q, status }, { enabled: canView && isFiltered });
  const activeQuery = isFiltered ? filtered : overview;

  // Keep the most recent matrix for this course visible while a filtered fetch settles so controls keep focus.
  const [cached, setCached] = useState<{ courseId: string; matrix: CourseProgressMatrix } | null>(null);
  if (activeQuery.data && (cached?.courseId !== courseId || cached.matrix !== activeQuery.data)) {
    setCached({ courseId, matrix: activeQuery.data });
  }

  if (accessLoading) return <p className="loading" role="status">{t("common.loading")}</p>;
  if (!can.view_grades) return <NotFoundScreen />;
  if (activeQuery.error && (activeQuery.error.status === 403 || activeQuery.error.status === 404)) {
    return <NotFoundScreen />;
  }

  const staleMatrix = cached?.courseId === courseId ? cached.matrix : undefined;
  const data = activeQuery.data ?? (isFiltered ? (staleMatrix ?? overview.data) : undefined);

  if (data?.mode === "off") {
    return (
      <div className="container">
        <CourseHeader courseId={courseId} />
        <section className={`card card-pad ${s.offCard}`} role="status">
          <div className={s.offIcon} aria-hidden="true">
            <Icon name="info" size={20} strokeWidth={2} />
          </div>
          <div className="grow">
            <h2 className={s.offTitle}>{t("pm.offBanner")}</h2>
            <p className="muted" style={{ marginTop: 4 }}>{t("pm.offBannerHint")}</p>
          </div>
          {settings && (
            <Link href={`${courseHref(courseId, "settings")}#completion`} className="btn btn-outline">
              {t("pm.openSettings")}
            </Link>
          )}
        </section>
      </div>
    );
  }

  const summarySource = overview.data ?? data;
  const totalRoster = summarySource?.students.length ?? 0;
  const completedRoster = summarySource?.students.filter((st) => st.course_completed).length ?? 0;
  const showPassMark = data?.mode === "all_tracked_and_pass_mark" && data.pass_mark != null;

  return (
    <div className="container">
      <CourseHeader courseId={courseId} />
      {data && (
        <div className={s.head}>
          <div>
            <h2 className={s.title}>{t("pm.title")}</h2>
            <p className="muted">{t("pm.lead")}</p>
          </div>
          <div className={s.summaryPills}>
            <span className="pill pill-strong">
              {t("pm.summaryCount", { completed: completedRoster, total: totalRoster })}
            </span>
            {showPassMark && (
              <span className="pill pill-accent">
                {t("pm.passMarkNote", { mark: wholePoints(data.pass_mark!) })}
              </span>
            )}
          </div>
        </div>
      )}

      {data && data.items.length > 0 && (
        <div className={s.toolbar}>
          <label className={`search ${s.searchBox}`}>
            <Icon name="search" size={16} />
            <input
              type="search"
              aria-label={t("pm.searchLabel")}
              placeholder={t("pm.searchPlaceholder")}
              value={searchText}
              onChange={(e) => setSearchText(e.target.value)}
            />
          </label>
          <div
            role="radiogroup"
            aria-label={t("pm.filterLabel")}
            className={`segmented ${s.filterGroup}`}
            onKeyDown={(e) => {
              const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
              if (!step) return;
              e.preventDefault();
              const idx = FILTERS.findIndex((f) => f.value === status);
              const next = FILTERS[((idx < 0 ? 0 : idx) + step + FILTERS.length) % FILTERS.length]!;
              setStatus(next.value);
              e.currentTarget.querySelector<HTMLElement>(`[data-filter="${next.value}"]`)?.focus();
            }}
          >
            {FILTERS.map((f) => (
              <button
                key={f.value}
                type="button"
                role="radio"
                data-filter={f.value}
                aria-checked={status === f.value}
                tabIndex={status === f.value ? 0 : -1}
                onClick={() => setStatus(f.value)}
              >
                {t(f.label)}
              </button>
            ))}
          </div>
        </div>
      )}

      {activeQuery.error ? (
        <LoadFailed title={errorText(activeQuery.error)} />
      ) : !data ? (
        <p className="loading" role="status">{t("common.loading")}</p>
      ) : data.items.length === 0 ? (
        <section className="card card-pad empty">
          <p style={{ fontWeight: 500, color: "var(--text)" }}>{t("pm.noTrackedItems")}</p>
          <p className="muted" style={{ marginTop: 4 }}>{t("pm.noTrackedItemsHint")}</p>
        </section>
      ) : data.students.length === 0 ? (
        <section className="card empty">
          <p>{totalRoster === 0 ? t("pm.emptyRoster") : t("pm.noStudents")}</p>
        </section>
      ) : (
        <div className={`card ${s.tableCard}`} aria-busy={activeQuery.isLoading || undefined}>
          <div className="table-wrap">
            <table className={`table ${s.matrix}`} aria-label={t("pm.tableLabel")}>
              <thead>
                <tr>
                  <th scope="col" className={s.stickyCol}>{t("pm.col.student")}</th>
                  <th scope="col" className={s.metricCol}>{t("pm.col.progress")}</th>
                  {showPassMark && <th scope="col" className={s.metricCol}>{t("pm.col.total")}</th>}
                  <th scope="col" className={s.statusCol}>{t("pm.col.status")}</th>
                  {data.items.map((col) => {
                    const hint = completionHint(col.completion_policy);
                    return (
                      <th key={col.id} scope="col" className={s.itemCol}>
                        <Link href={itemHref(courseId, col.id)} className={s.itemLink}>
                          {col.title}
                        </Link>
                        <span className={s.itemMeta}>{itemTypeLabel(col.item_type, t)}</span>
                        {hint && <span className={s.itemPolicy}>{hint}</span>}
                      </th>
                    );
                  })}
                </tr>
              </thead>
              <tbody>
                {data.students.map((student) => {
                  const st = studentStatus(student.course_completed, student.completed_count);
                  const pct = student.total_count > 0 ? Math.min(100, Math.round((student.completed_count / student.total_count) * 100)) : 0;
                  const cellMap = new Map<string, ProgressCell>(student.items.map((c) => [c.item_id, c]));
                  return (
                    <tr key={student.student_id}>
                      <th scope="row" className={s.stickyCol}>
                        <div className={s.studentCell}>
                          <span aria-hidden="true" className={s.avatar}>{initials(student.name, student.surname)}</span>
                          <span className={s.studentName}>{student.name} {student.surname}</span>
                        </div>
                      </th>
                      <td className={s.metricCol}>
                        <div className={s.progressCell}>
                          <span className={s.progressFrac}>{student.completed_count} / {student.total_count}</span>
                          <span className="muted" style={{ fontSize: 12 }}>{t("progress.percent", { pct })}</span>
                        </div>
                        <span className={`meter ${s.rowMeter}`} aria-hidden="true">
                          <span data-done={student.course_completed || undefined} style={{ width: `${pct}%` }} />
                        </span>
                      </td>
                      {showPassMark && (
                        <td className={s.metricCol}>
                          {student.current_total != null ? (
                            <span className={student.pass_mark_met ? s.totalMet : s.totalUnmet}>
                              {wholePoints(student.current_total)}
                            </span>
                          ) : (
                            <span className="muted">—</span>
                          )}
                        </td>
                      )}
                      <td className={s.statusCol}>
                        <div className={s.statusCell}>
                          <StatusPill tone={st.tone}>
                            {student.course_completed && <Icon name="check" size={13} strokeWidth={2.4} />}
                            {t(st.label)}
                          </StatusPill>
                          {student.course_completed && student.completed_at && (
                            <span className={s.cellSub}>{t("progress.completedOn", { day: dayLabel(student.completed_at) })}</span>
                          )}
                        </div>
                      </td>
                      {data.items.map((col) => {
                        const cell = cellMap.get(col.id);
                        const done = cell?.done === true;
                        const doneDay = done && cell.completed_at ? dayLabel(cell.completed_at) : null;
                        const cellText = done
                          ? (doneDay ? t("pm.cellDoneOn", { day: doneDay }) : t("pm.cellDone"))
                          : t("pm.cellNotDone");
                        return (
                          <td key={col.id} className={s.itemCell}>
                            {done ? (
                              <span className={s.cellDone} title={cellText}>
                                <Icon name="check" size={16} strokeWidth={2.4} />
                                {doneDay && <span aria-hidden="true" className={s.cellDate}>{doneDay}</span>}
                                <span className="sr-only">{cellText}</span>
                              </span>
                            ) : (
                              <span className={s.cellPending} title={cellText}>
                                <span aria-hidden="true" className={s.dash} />
                                <span className="sr-only">{cellText}</span>
                              </span>
                            )}
                          </td>
                        );
                      })}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </div>
  );
}
