"use client";

import { useState } from "react";
import { errorText } from "@/lib/api/client";
import { useT } from "@/lib/i18n";
import { useUpdateItem, type ItemPatch } from "@/lib/api/hooks/content";
import { useContentTree, useItemMeta } from "@/lib/api/hooks/courses";
import { useGradebookStructure, usePlaceAssignments } from "@/lib/api/hooks/gradebook";
import { useInstitution } from "@/lib/api/hooks/institution";
import { useCourseAccess } from "@/components/course/useCourseAccess";
import { findItem } from "@/lib/course";
import { acceptProblem, fileConfigOf, parseAccept, splitAccept, validMaxFiles } from "@/lib/fileAssignment";
import { isoToLocal, localToIso } from "@/lib/format";
import type { Item } from "@/lib/api/types";
import { AcceptPicker } from "./AcceptPicker";
import { Switch } from "./AuthorBar";
import { CompletionPolicyField, completionPolicyPatch, isCompletionPolicyError, useCompletionPolicy } from "./CompletionPolicyField";

/** Points, deadline, attempts and late rules of an assignment (ADR-0021, ADR-0035). Saved with its own button. */
export function AssignmentSettings({ item, courseId, pointsLocked, hideCompletion }: { item: Item; courseId: string; pointsLocked?: boolean; hideCompletion?: boolean }) {
  const t = useT();
  const a = item.assignment!;
  const meta = useItemMeta(courseId);
  const update = useUpdateItem(courseId);
  const institution = useInstitution();
  const { can } = useCourseAccess(courseId);
  const canPlace = institution.data?.grading_scale === "hundred" && can.view_grades && can.grade;
  const structure = useGradebookStructure(courseId, canPlace);
  const place = usePlaceAssignments(courseId);
  const tree = useContentTree(courseId);
  const noSubmission = item.type === "no_submission";
  const isFile = item.type === "file";
  const [points, setPoints] = useState(a.max_points);
  const [hasDue, setHasDue] = useState(!!a.due_at);
  const [due, setDue] = useState(a.due_at ? isoToLocal(a.due_at) : "");
  const [attempts, setAttempts] = useState(a.max_attempts == null ? "" : String(a.max_attempts));
  const [late, setLate] = useState(!!a.accept_late);
  const [lateUntil, setLateUntil] = useState(a.late_until ? isoToLocal(a.late_until) : "");
  const [onDeadline, setOnDeadline] = useState<string>(a.on_deadline ?? "keep_draft");
  const file = fileConfigOf(a.config);
  const [maxFiles, setMaxFiles] = useState(String(file.max_files));
  const [menu, setMenu] = useState(() => splitAccept(file.accept).menu);
  const [acceptText, setAcceptText] = useState(() => splitAccept(file.accept).other.join(", "));
  const other = parseAccept(acceptText);
  // The menu comes first; a type typed by hand that the menu already has is not listed twice.
  const accept = [...menu, ...other.filter((e) => !menu.includes(e))];
  const acceptBad = acceptProblem(other) ?? (accept.length > 30 ? acceptProblem(accept) : null);
  const maxBad = !validMaxFiles(maxFiles);
  const classOn = meta.data?.items[item.id]?.class_on;
  const [classDay, setClassDay] = useState<string | null>(null);
  const [completionPolicy, setCompletionPolicy] = useCompletionPolicy(item);
  const [groupOverride, setGroupOverride] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const err = (f: string) => update.error?.errors.find((x) => x.field === f)?.message;
  const serverGroup = structure.data?.columns.find((c) => c.assignment_id === item.id)?.group ?? "";
  const countsIn = groupOverride ?? serverGroup;
  const topModuleTitle = tree.data ? findItem(tree.data, item.id)?.top.title : undefined;

  async function save() {
    setSaved(false);
    place.reset();
    const patch: ItemPatch = { ...(pointsLocked ? {} : { max_points: points }) };
    if (!noSubmission) {
      if (hasDue && due) Object.assign(patch, { due_at: localToIso(due), on_deadline: onDeadline, accept_late: late, late_until: late && lateUntil ? localToIso(lateUntil) : null });
      else Object.assign(patch, { due_at: null, on_deadline: null, accept_late: null, late_until: null });
      Object.assign(patch, { max_attempts: attempts.trim() === "" ? null : Number(attempts) });
    }
    if (isFile) patch.config = { max_files: Number(maxFiles), ...(accept.length > 0 ? { accept } : {}) };
    if (noSubmission && classDay !== null) patch.class_on = classDay || null;
    if (!hideCompletion) Object.assign(patch, completionPolicyPatch(completionPolicy, item.completion_policy));
    const updated = await update.run(item.id, patch);
    if (updated) {
      if (!hideCompletion) setCompletionPolicy(updated.completion_policy);
      if (canPlace && structure.data?.settings.layout === "custom" && countsIn !== serverGroup) {
        const placed = await place.run([item.id], countsIn === "" ? null : countsIn);
        if (!placed) return;
        setGroupOverride(null);
      }
      setSaved(true);
    }
  }

  return (
    <div className="stack" style={{ gap: 16 }}>
      {!pointsLocked && (
        <div className="field">
          <label htmlFor="as-points">{t("cm.points")}</label>
          <input id="as-points" className="input" style={{ maxWidth: 160 }} inputMode="decimal" value={points} onChange={(e) => { setPoints(e.target.value); setSaved(false); }} aria-invalid={!!err("max_points")} />
          {err("max_points") && <p className="hint" style={{ color: "var(--danger)" }}>{err("max_points")}</p>}
        </div>
      )}
      {noSubmission ? (
        <div className="field">
          <label htmlFor="as-class">{t("as.classDate")}</label>
          <input id="as-class" className="input" type="date" style={{ maxWidth: 200 }} value={classDay ?? (classOn ? isoToLocal(classOn).slice(0, 10) : "")} onChange={(e) => { setClassDay(e.target.value); setSaved(false); }} />
          <p className="hint">{t("as.classHint")}</p>
        </div>
      ) : (
        <>
          <div className="switchRow" style={{ display: "flex", justifyContent: "space-between", gap: 12, alignItems: "center" }}>
            <span style={{ fontSize: 14, fontWeight: 500 }}>{t("as.hasDeadline")}</span>
            <Switch checked={hasDue} onChange={(v) => { setHasDue(v); setSaved(false); }} label={t("as.hasDeadline")} />
          </div>
          {hasDue && (
            <>
              <div className="field">
                <label htmlFor="as-due">{t("as.deadline")}</label>
                <input id="as-due" className="input" type="datetime-local" value={due} onChange={(e) => { setDue(e.target.value); setSaved(false); }} aria-invalid={!!err("due_at")} />
                {err("due_at") && <p className="hint" style={{ color: "var(--danger)" }}>{err("due_at")}</p>}
              </div>
              <div className="field">
                <label htmlFor="as-dl">{t("as.atDeadline")}</label>
                <select id="as-dl" className="select" value={onDeadline} onChange={(e) => { setOnDeadline(e.target.value); setSaved(false); }}>
                  <option value="keep_draft">{t("as.keepDraft")}</option>
                  <option value="auto_submit">{t("as.autoSubmit")}</option>
                </select>
              </div>
              <div style={{ display: "flex", justifyContent: "space-between", gap: 12, alignItems: "center" }}>
                <span style={{ fontSize: 14, fontWeight: 500 }}>{t("as.acceptLate")}</span>
                <Switch checked={late} onChange={(v) => { setLate(v); setSaved(false); }} label={t("as.acceptLate")} />
              </div>
              {late && (
                <div className="field">
                  <label htmlFor="as-late">{t("as.lateUntil")}</label>
                  <input id="as-late" className="input" type="datetime-local" value={lateUntil} onChange={(e) => { setLateUntil(e.target.value); setSaved(false); }} />
                </div>
              )}
            </>
          )}
          <div className="field">
            <label htmlFor="as-att">{t("as.attempts")}</label>
            <input id="as-att" className="input" style={{ maxWidth: 160 }} inputMode="numeric" placeholder={t("as.unlimited")} value={attempts} onChange={(e) => { setAttempts(e.target.value); setSaved(false); }} aria-invalid={!!err("max_attempts")} />
            <p className="hint">{t("as.attemptsHint")}</p>
            {err("max_attempts") && <p className="hint" style={{ color: "var(--danger)" }}>{err("max_attempts")}</p>}
          </div>
        </>
      )}
      {isFile && (
        <>
          <div className="field">
            <label htmlFor="as-maxfiles">{t("as.maxFiles")}</label>
            <input id="as-maxfiles" className="input" style={{ maxWidth: 160 }} inputMode="numeric" value={maxFiles} onChange={(e) => { setMaxFiles(e.target.value); setSaved(false); }} aria-invalid={maxBad} aria-describedby="as-maxfiles-hint" />
            <p id="as-maxfiles-hint" className="hint" style={maxBad ? { color: "var(--danger)" } : undefined}>{maxBad ? t("as.maxFilesError") : t("as.maxFilesHint")}</p>
          </div>
          <div className="field">
            <span className="label" id="as-accept-label">{t("as.accept")}</span>
            <p className="hint">{t("as.acceptHint")}</p>
            <AcceptPicker value={menu} onChange={(next) => { setMenu(next); setSaved(false); }} />
          </div>
          <div className="field">
            <label htmlFor="as-accept">{t("as.acceptOther")}</label>
            <input id="as-accept" className="input" placeholder=".tex, .dwg" value={acceptText} onChange={(e) => { setAcceptText(e.target.value); setSaved(false); }} aria-invalid={!!acceptBad || !!err("config")} aria-describedby="as-accept-hint" />
            <p id="as-accept-hint" className="hint" style={acceptBad || err("config") ? { color: "var(--danger)" } : undefined}>
              {acceptBad ? (acceptBad.kind === "many" ? t("as.acceptMany") : t(acceptBad.kind === "bad" ? "as.acceptBad" : "as.acceptTwice", { entry: acceptBad.entry })) : err("config") ?? t("as.acceptOtherHint")}
            </p>
          </div>
        </>
      )}
      {!hideCompletion && (
        <CompletionPolicyField
          itemType={item.type}
          maxPoints={points}
          value={completionPolicy}
          onChange={(next) => { setCompletionPolicy(next); setSaved(false); }}
          error={update.error}
        />
      )}
      {canPlace && structure.data && (
        structure.data.settings.layout === "custom" ? (
          <div className="field">
            <label htmlFor="as-counts-in">{t("as.countsIn")}</label>
            <select id="as-counts-in" className="select" value={countsIn} onChange={(e) => { setGroupOverride(e.target.value); setSaved(false); place.reset(); }}>
              <option value="">{t("as.notSorted")}</option>
              {structure.data.groups.map((g) => <option key={g.key} value={g.key}>{g.title}</option>)}
            </select>
          </div>
        ) : (
          <div className="field">
            <span className="label">{t("as.countsIn")}</span>
            <p className="hint">{t("as.countsInCourseLayout", { module: topModuleTitle ?? "—" })}</p>
          </div>
        )
      )}
      {update.error && !update.error.errors.length && (hideCompletion || !isCompletionPolicyError(update.error, completionPolicy.kind)) && <p role="alert" className="alert alert-danger">{update.error.detail ?? update.error.title}</p>}
      {place.error && <p role="alert" className="alert alert-danger">{errorText(place.error)}</p>}
      <div className="row" style={{ gap: 12 }}>
        <button type="button" className="btn btn-primary" onClick={save} disabled={update.pending || place.pending || (isFile && (maxBad || !!acceptBad))}>{t("as.save")}</button>
        <span role="status" className="muted" style={{ fontSize: 14 }}>{saved ? t("cs.saved") : ""}</span>
      </div>
    </div>
  );
}
