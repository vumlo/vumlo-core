"use client";

import Link from "next/link";
import { useMemo, useState } from "react";
import { ItemTile } from "@/components/ItemTile";
import { StatusPill } from "@/components/StatusPill";
import { useMyFinalGrades } from "@/lib/api/hooks/finalGrades";
import { useMyWork } from "@/lib/api/hooks/work";
import type { MyFinalGradesCourseEntryDto, MyWorkItem } from "@/lib/api/types";
import { now } from "@/lib/clock";
import { dueShort, finalGradeStatus, formatFinalGradeScore, statusPill } from "@/lib/course";
import { sumPoints } from "@/lib/points";
import { useT } from "@/lib/i18n";
import s from "./Grades.module.css";
import { courseHref, itemHref } from "@/lib/routes";

function FinalCourseBar({ entry }: { entry: MyFinalGradesCourseEntryDto }) {
  const t = useT();
  return (
    <div role="group" className={s.finalBar} aria-label={t("fg.overviewLabel")}>
      <span className={s.finalBarLabel}>{t("fg.overviewLabel")}</span>
      <div className={s.finalPills}>
        {entry.periods.map((p) => {
          if (p.score != null) {
            const scoreLabel = formatFinalGradeScore(p.score, entry.grading_scale, entry.target);
            return (
              <StatusPill key={p.period_id} tone="strong">
                {`${p.period_title}: ${scoreLabel}`}
              </StatusPill>
            );
          }
          if (p.status != null) {
            const pill = finalGradeStatus(p.status);
            return (
              <StatusPill key={p.period_id} tone={pill.tone}>
                {`${p.period_title}: ${pill.label}`}
              </StatusPill>
            );
          }
          return null;
        })}
      </div>
    </div>
  );
}

/** Grades across all courses. Only published grades carry a score; everything else shows its state. */
export function StudentGrades() {
  const t = useT();
  const work = useMyWork();
  const myFinalGrades = useMyFinalGrades();
  const [filter, setFilter] = useState<"all" | "graded">("all");

  const finalCourses = useMemo(
    () => (myFinalGrades.data?.courses ?? []).filter((c) => c.periods.length > 0),
    [myFinalGrades.data],
  );
  const finalByCourse = useMemo(
    () => new Map(finalCourses.map((c) => [c.course_id, c])),
    [finalCourses],
  );

  const terms = useMemo(() => {
    const label = (name?: string | null) => name ?? t("courses.noTerm");
    const names = new Set<string>();
    const ends = new Map<string, string>();
    for (const c of work.data?.courses ?? []) {
      names.add(label(c.term_name));
      if (c.term_ends_on) ends.set(label(c.term_name), c.term_ends_on);
    }
    for (const c of finalCourses) {
      names.add(label(c.term_name));
    }
    // Newest first, by the last day of the term (`YYYY-MM-DD`, so it compares as text); a name says nothing about order.
    // A term only a former course's final grade knows has no date here and goes last.
    return [...names].sort((a, b) => (ends.get(b) ?? "").localeCompare(ends.get(a) ?? "") || b.localeCompare(a));
  }, [work.data, finalCourses, t]);

  const [term, setTerm] = useState<string>("");
  const activeTerm = term || terms[0] || "";
  const today = now();

  const courses = (work.data?.courses ?? [])
    .filter((c) => (c.term_name ?? t("courses.noTerm")) === activeTerm)
    .map((c) => {
      const rows = (work.data?.items ?? []).filter((i) => i.course_id === c.id && i.type !== "form");
      const graded = rows.filter((r) => r.status === "graded");
      return {
        c,
        rows: rows.filter((r) => filter === "all" || r.status === "graded"),
        total: rows.length,
        graded,
        finalEntry: finalByCourse.get(c.id),
      };
    });

  const workCourseIds = useMemo(
    () => new Set((work.data?.courses ?? []).map((c) => c.id)),
    [work.data],
  );
  const extraFinalCourses = finalCourses.filter(
    (fc) => !workCourseIds.has(fc.course_id) && (fc.term_name ?? t("courses.noTerm")) === activeTerm,
  );

  return (
    <div className="container">
      <div className="page-head" style={{ alignItems: "center" }}>
        <div style={{ flex: "1 1 auto" }}>
          <h1 className="page-title">{t("nav.grades")}</h1>
          <p className="page-sub">{activeTerm}. {t("grades.lead")}</p>
        </div>
        <select aria-label={t("newCourse.term")} className="select" style={{ width: "auto", minHeight: 40 }} value={activeTerm} onChange={(e) => setTerm(e.target.value)}>
          {terms.map((name) => <option key={name}>{name}</option>)}
        </select>
        <div role="radiogroup" aria-label={t("grades.show")} className="segmented">
          <button type="button" role="radio" aria-checked={filter === "all"} onClick={() => setFilter("all")}>{t("grades.allWork")}</button>
          <button type="button" role="radio" aria-checked={filter === "graded"} onClick={() => setFilter("graded")}>{t("grades.gradedOnly")}</button>
        </div>
      </div>
      {!work.data || (courses.length === 0 && extraFinalCourses.length === 0 && !myFinalGrades.data && !myFinalGrades.error) ? (
        <p className="loading" role="status">{t("common.loading")}</p>
      ) : courses.length === 0 && extraFinalCourses.length === 0 ? (
        <p className="empty">{t("grades.noCourses")}</p>
      ) : (
        <div className={s.stack}>
          {courses.map(({ c, rows, total, graded, finalEntry }) => {
            const sum = graded.length ? sumPoints(graded.map((g) => g.score ?? "0")) : null;
            const max = graded.length ? sumPoints(graded.map((g) => g.max_points)) : null;
            return (
              <section key={c.id} aria-label={c.title} className="card card-list">
                <div className={s.head}>
                  <span className="tag">{c.code}</span>
                  <Link href={courseHref(c.id)} className={s.course}>{c.title}</Link>
                  <span className="muted" style={{ fontSize: 14 }}>{t("grades.gradedCount", { n: graded.length, total })}</span>
                  {sum && <span style={{ whiteSpace: "nowrap" }}><span style={{ fontSize: 18, fontWeight: 600 }}>{sum}</span><span className="muted" style={{ fontSize: 13 }}> / {max}</span></span>}
                </div>
                {finalEntry && finalEntry.periods.length > 0 && <FinalCourseBar entry={finalEntry} />}
                <div role="table" aria-label={t("grades.tableLabel", { title: c.title })}>
                  {rows.map((r: MyWorkItem) => {
                    const p = statusPill(r.status);
                    return (
                      <Link key={r.assignment_id} href={itemHref(r.course_id, r.assignment_id)} role="row" className={s.row}>
                        <span role="cell" className={s.cellMain}><ItemTile kind="assignment" small /><span className="ellipsis" style={{ fontWeight: 500 }}>{r.title}</span></span>
                        <span role="cell" className={s.cellDate}>{dueShort(r.due_at ?? null, r.class_on, today)}</span>
                        <span role="cell" className={s.cellStatus}><StatusPill tone={p.tone}>{p.label}</StatusPill></span>
                        <span role="cell" className={s.cellScore}>
                          <span className={s.score} style={{ fontWeight: r.score ? 600 : 400, color: r.score ? undefined : "var(--muted)" }}>{r.score ?? "—"}</span><span className="muted" style={{ fontSize: 13 }}> / {r.max_points}</span>
                        </span>
                      </Link>
                    );
                  })}
                  {rows.length === 0 && <p className="muted" style={{ padding: "16px 20px", fontSize: 14 }}>{t("grades.noneHere")}</p>}
                </div>
              </section>
            );
          })}
          {extraFinalCourses.map((fc) => (
            <section key={fc.course_id} aria-label={fc.course_title} className="card card-list">
              <div className={s.head}>
                <span className="tag">{fc.course_code}</span>
                <Link href={courseHref(fc.course_id)} className={s.course}>{fc.course_title}</Link>
                {fc.former && <span className="pill">{t("fg.formerBadge")}</span>}
              </div>
              <FinalCourseBar entry={fc} />
            </section>
          ))}
        </div>
      )}
      <p className="muted" style={{ margin: "16px 4px 0", fontSize: 13 }}>{t("grades.note")}</p>
    </div>
  );
}
