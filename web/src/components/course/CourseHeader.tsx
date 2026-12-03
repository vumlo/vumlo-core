"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { useState, type ReactNode } from "react";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Icon } from "@/components/Icon";
import { StatusPill } from "@/components/StatusPill";
import { useCourse, useCourseInfo, usePublishCourse } from "@/lib/api/hooks/courses";
import { useMyProgress } from "@/lib/api/hooks/progress";
import { ownerName } from "@/lib/course";
import { dayLabel, plural } from "@/lib/format";
import { useT } from "@/lib/i18n";
import { wholePoints } from "@/lib/points";
import { courseHref } from "@/lib/routes";
import { canReadMyProgress } from "./completion";
import { useCourseAccess } from "./useCourseAccess";
import s from "./CourseHeader.module.css";

type Tab = { id: string; label: string; href: string };

/** Breadcrumb, title, subtitle and the section tabs shared by every course screen. */
export function CourseHeader({ courseId, subtitle }: { courseId: string; subtitle?: ReactNode }) {
  const t = useT();
  const pathname = usePathname();
  const course = useCourse(courseId);
  const info = useCourseInfo(courseId);
  const { can, staff, settings, loading: accessLoading } = useCourseAccess(courseId);
  const publish = usePublishCourse(courseId);
  const [asking, setAsking] = useState(false);
  const showMyProgress = canReadMyProgress(course.data, staff, accessLoading);
  const myProgress = useMyProgress(courseId, { enabled: showMyProgress });
  // A draft course is invisible to students, whoever is on its roster (ADR-0019): say so, and offer the fix to whoever may make it.
  const draft = staff && course.data?.status === "draft";
  const tabs: Tab[] = [
    { id: "content", label: t("course.content"), href: courseHref(courseId) },
    { id: "grades", label: t(can.view_grades ? "course.gradebook" : "course.myGrades"), href: courseHref(courseId, "grades") },
    ...(can.view_grades ? [{ id: "progress", label: t("course.progress"), href: courseHref(courseId, "progress") }] : []),
    { id: "people", label: t("course.people"), href: courseHref(courseId, "people") },
    ...(settings ? [{ id: "settings", label: t("course.settings"), href: courseHref(courseId, "settings") }] : []),
  ];
  const current = pathname.startsWith("/course/grades")
    ? "grades"
    : pathname.startsWith("/course/progress")
      ? "progress"
      : pathname.startsWith("/course/people")
        ? "people"
        : pathname.startsWith("/course/settings")
          ? "settings"
          : "content";
  const progress = showMyProgress && myProgress.data && myProgress.data.mode !== "off" ? myProgress.data : null;
  const pct = progress && progress.total_count > 0 ? Math.min(100, Math.round((progress.completed_count / progress.total_count) * 100)) : 0;
  const passMark = progress?.pass_mark != null ? wholePoints(progress.pass_mark) : null;
  const currentTotal = progress?.current_total != null ? wholePoints(progress.current_total) : null;
  const i = info.data;
  const defaultSub = !i
    ? ""
    : staff
      ? `${i.term_name ?? t("courses.noTerm")}, ${plural(i.student_count, "student")}${i.former_count ? ` ${t("course.and")} ${plural(i.former_count, "former student")}` : ""}`
      : `${i.term_name ?? ""}${i.term_name ? ", " : ""}${t("course.taughtBy", { name: ownerName(i) ?? "" })}`;

  return (
    <>
      <nav aria-label={t("common.breadcrumb")} className="crumbs">
        <Link href="/courses">{t("nav.courses")}</Link>
        <span aria-hidden="true" style={{ padding: "0 8px" }}>/</span>
        <span aria-current="page">{i?.code || course.data?.title || "…"}</span>
      </nav>
      <h1 className="page-title" style={{ margin: "8px 0 4px" }}>
        {course.data?.title ?? " "}
        {draft && <>{" "}<StatusPill tone="plain">{t("common.draft")}</StatusPill></>}
      </h1>
      <p className="muted">{subtitle ?? defaultSub}</p>
      {draft && (
        <div role="status" className="alert alert-info" style={{ margin: "12px 0", flexWrap: "wrap", alignItems: "center" }}>
          <span style={{ flex: "1 1 320px" }}>{t("course.draftNote")}</span>
          {can.manage_course && <button type="button" className="btn btn-primary" onClick={() => { publish.reset(); setAsking(true); }}>{t("course.publish")}</button>}
        </div>
      )}
      {asking && (
        <ConfirmDialog
          title={t("course.publishQ")}
          confirm={t("course.publishConfirm")}
          pending={publish.pending}
          error={publish.error?.detail ?? publish.error?.title}
          onClose={() => setAsking(false)}
          onConfirm={async () => { if (await publish.run()) setAsking(false); }}
        >
          {t("course.publishLead")}
        </ConfirmDialog>
      )}
      {progress && (
        <section aria-label={t("progress.barLabel")} className={s.progressBox}>
          <div className={s.progressTop}>
            <span className={s.progressSummary}>
              {t("progress.summary", { completed: progress.completed_count, total: progress.total_count })}
            </span>
            <span className={s.progressPct}>
              {t("progress.percent", { pct })}
            </span>
            <div className={s.progressBadges}>
              {progress.course_completed && (
                <StatusPill tone="ok">
                  <Icon name="check" size={13} strokeWidth={2.4} /> {t("progress.completedBadge")}
                </StatusPill>
              )}
              {progress.course_completed && progress.completed_at && (
                <span className={s.progressDate}>
                  {t("progress.completedOn", { day: dayLabel(progress.completed_at) })}
                </span>
              )}
              {progress.mode === "all_tracked_and_pass_mark" && passMark !== null && (
                <>
                  {currentTotal !== null && (
                    <span className={s.progressDate}>
                      {t("progress.passMarkStatus", { total: currentTotal, mark: passMark })}
                    </span>
                  )}
                  <StatusPill tone={progress.pass_mark_met ? "ok" : "plain"}>
                    {t(progress.pass_mark_met ? "progress.passMarkMet" : "progress.passMarkUnmet", { mark: passMark })}
                  </StatusPill>
                </>
              )}
            </div>
          </div>
          <div
            role="progressbar"
            aria-label={t("progress.barLabel")}
            aria-valuemin={0}
            aria-valuemax={progress.total_count}
            aria-valuenow={progress.completed_count}
            aria-valuetext={`${t("progress.summary", { completed: progress.completed_count, total: progress.total_count })} (${t("progress.percent", { pct })})`}
            className={`meter ${s.meter}`}
          >
            <span data-done={progress.course_completed || undefined} style={{ width: `${pct}%` }} />
          </div>
        </section>
      )}
      <div role="tablist" aria-label={t("course.sections")} className="tabs">
        {tabs.map((t) => (
          <Link key={t.id} href={t.href} role="tab" aria-selected={t.id === current}>{t.label}</Link>
        ))}
      </div>
    </>
  );
}
