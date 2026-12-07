"use client";

import { useMemo, useState } from "react";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Dialog } from "@/components/Dialog";
import { Icon } from "@/components/Icon";
import { StatusPill } from "@/components/StatusPill";
import { errorText } from "@/lib/api/client";
import { useCoursePeople } from "@/lib/api/hooks/courses";
import {
  useApplyFinalPeriodPreset,
  useApplySuggestedFinalGrades,
  useFinalGradeBoard,
  useFinalGradeHistory,
  usePublishFinalGrades,
  useSaveFinalGradeDraft,
} from "@/lib/api/hooks/finalGrades";
import type {
  FinalGradeBoardRowDto,
  FinalGradeCellDto,
  FinalStatusDto,
  GradingPeriodDto,
  GradingScale,
  PeriodPresetKind,
} from "@/lib/api/types";
import type { PillTone } from "@/lib/course";
import { dateTime, initials } from "@/lib/format";
import { useT } from "@/lib/i18n";
import { toCents, wholePoints } from "@/lib/points";
import { FinalPeriodsDialog } from "./FinalPeriodsDialog";
import s from "./FinalGradesBoard.module.css";
import { useCourseAccess } from "./useCourseAccess";

const STATUSES: readonly FinalStatusDto[] = ["not_attested", "exempt", "passed", "failed"];

function statusTone(status: FinalStatusDto): PillTone {
  switch (status) {
    case "passed":
      return "ok";
    case "failed":
      return "danger";
    case "exempt":
      return "accent";
    case "not_attested":
      return "plain";
  }
}

type CellValidation = {
  scoreError?: string;
  commentError?: string;
};

function validateDraftInputs({
  kind,
  score,
  status,
  comment,
  gradingScale,
  target,
  t,
}: {
  kind: "numeric" | "status";
  score: string;
  status: FinalStatusDto | "";
  comment: string;
  gradingScale: GradingScale;
  target: string;
  t: ReturnType<typeof useT>;
}): CellValidation {
  const result: CellValidation = {};
  const trimmedScore = score.trim();
  const trimmedComment = comment.trim();

  if (kind === "numeric" && trimmedScore !== "") {
    if (gradingScale === "twelve") {
      const validTwelve = /^\d+$/.test(trimmedScore) && Number(trimmedScore) >= 1 && Number(trimmedScore) <= 12;
      if (!validTwelve) result.scoreError = t("fg.err.invalidScoreTwelve");
    } else {
      const validHundred =
        /^\d+(\.\d{1,2})?$/.test(trimmedScore) &&
        toCents(trimmedScore) >= 0 &&
        toCents(trimmedScore) <= toCents(target);
      if (!validHundred) {
        result.scoreError = t("fg.err.invalidScoreHundred", { target: wholePoints(target) });
      }
    }
  }

  if (trimmedComment.length > 4000) {
    result.commentError = t("fg.err.commentTooLong");
  } else {
    const hasGrade = (kind === "numeric" && trimmedScore !== "") || (kind === "status" && status !== "");
    if (!hasGrade && trimmedComment.length > 0) {
      result.commentError = t("fg.err.commentNeedsGrade");
    }
  }

  return result;
}

/** Staff final-grades board with presets, suggestions, draft editing, publishing, and history (ADR-0100). */
export function FinalGradesBoard({ courseId }: { courseId: string }) {
  const t = useT();
  const { can } = useCourseAccess(courseId);
  const board = useFinalGradeBoard(courseId);
  const people = useCoursePeople(courseId);

  const applyPreset = useApplyFinalPeriodPreset(courseId);
  const applySuggested = useApplySuggestedFinalGrades(courseId);
  const publishGrades = usePublishFinalGrades(courseId);

  const [q, setQ] = useState("");
  const [group, setGroup] = useState("all");
  const [selectedPeriodId, setSelectedPeriodId] = useState<string | null>(null);
  const [periodsDialog, setPeriodsDialog] = useState<{ open: boolean; initialCreate: boolean }>({
    open: false,
    initialCreate: false,
  });
  const [editing, setEditing] = useState<{ studentId: string; periodId: string } | null>(null);
  const [historyTarget, setHistoryTarget] = useState<{ student: FinalGradeBoardRowDto; period: GradingPeriodDto } | null>(
    null,
  );
  const [applyOpen, setApplyOpen] = useState(false);
  const [overwriteDrafts, setOverwriteDrafts] = useState(false);
  const [publishOpen, setPublishOpen] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  const groupOf = useMemo(
    () => new Map((people.data?.people ?? []).map((p) => [p.user_id, p.group ?? t("people.direct")])),
    [people.data, t],
  );
  const groups = useMemo(
    () => [
      ...new Set(
        (people.data?.people ?? [])
          .filter((p) => p.role === "student" && !p.former)
          .map((p) => p.group ?? t("people.direct")),
      ),
    ],
    [people.data, t],
  );

  if (!board.data) {
    if (board.error) {
      return (
        <p role="alert" className="alert alert-danger" style={{ marginTop: 16 }}>
          {errorText(board.error)}
        </p>
      );
    }
    return (
      <p className="loading" role="status">
        {t("common.loading")}
      </p>
    );
  }

  const data = board.data;
  const periods = data.periods;
  const effectiveTarget = data.target ?? "100.00";
  const activePeriod = periods.find((p) => p.id === selectedPeriodId) ?? periods[0] ?? null;

  const filteredRows = data.rows.filter(
    (r) =>
      `${r.name} ${r.surname}`.toLowerCase().includes(q.trim().toLowerCase()) &&
      (group === "all" || groupOf.get(r.user_id) === group),
  );

  function periodDraftCount(periodId: string): number {
    return data.rows.filter(
      (r) => !r.former && r.cells.some((c) => c.period_id === periodId && c.has_unpublished_changes),
    ).length;
  }

  const activeDraftCount = activePeriod ? periodDraftCount(activePeriod.id) : 0;

  async function handlePreset(preset: PeriodPresetKind) {
    setNotice(null);
    setEditing(null);
    applyPreset.reset();
    await applyPreset.run(preset);
  }

  async function handleApplySuggested() {
    if (!activePeriod) return;
    setNotice(null);
    const res = await applySuggested.run(activePeriod.id, { overwrite: overwriteDrafts });
    if (res) {
      setApplyOpen(false);
      setEditing(null);
      setNotice(t("fg.appliedResult", { applied: res.applied_count, skipped: res.skipped_count }));
    }
  }

  async function handlePublish() {
    if (!activePeriod) return;
    setNotice(null);
    const res = await publishGrades.run(activePeriod.id, {});
    if (res) {
      setPublishOpen(false);
      setEditing(null);
      setNotice(t("fg.publishedResult", { n: res.published.length }));
    }
  }

  return (
    <div className={s.board}>
      {periods.length === 0 ? (
        <section className={`card ${s.emptyCard}`} aria-label={t("fg.title")}>
          <div>
            <h2 className={s.emptyTitle}>{t("fg.emptyTitle")}</h2>
            <p className="muted" style={{ marginTop: 4 }}>
              {t("fg.emptyLead")}
            </p>
          </div>
          {can.manage_final_grades && (
            <>
              <div className={s.presetGrid}>
                <button
                  type="button"
                  className={s.presetBtn}
                  disabled={applyPreset.pending}
                  onClick={() => void handlePreset("school_year")}
                >
                  <span className={s.presetTitle}>{t("fg.preset.schoolYear")}</span>
                  <span className={s.presetDesc}>{t("fg.preset.schoolYearDesc")}</span>
                </button>
                <button
                  type="button"
                  className={s.presetBtn}
                  disabled={applyPreset.pending}
                  onClick={() => void handlePreset("single_final")}
                >
                  <span className={s.presetTitle}>{t("fg.preset.singleFinal")}</span>
                  <span className={s.presetDesc}>{t("fg.preset.singleFinalDesc")}</span>
                </button>
              </div>
              <div>
                <button
                  type="button"
                  className="btn"
                  onClick={() => {
                    setEditing(null);
                    setPeriodsDialog({ open: true, initialCreate: true });
                  }}
                >
                  <Icon name="plus" size={16} strokeWidth={2} />
                  {t("fg.addPeriod")}
                </button>
              </div>
              {applyPreset.error && (
                <p role="alert" className="alert alert-danger">
                  {errorText(applyPreset.error)}
                </p>
              )}
            </>
          )}
        </section>
      ) : (
        <>
          <div className={s.periodBar}>
            <div role="tablist" aria-label={t("fg.periodSelect")} className={s.periodTabs}>
              {periods.map((p) => {
                const drafts = periodDraftCount(p.id);
                const selected = activePeriod?.id === p.id;
                return (
                  <button
                    key={p.id}
                    type="button"
                    role="tab"
                    aria-selected={selected}
                    className={s.periodTab}
                    onClick={() => {
                      setSelectedPeriodId(p.id);
                      setNotice(null);
                    }}
                  >
                    <span>{p.title}</span>
                    <span className={s.periodTabBadge}>{t(`fg.source.${p.source}`)}</span>
                    {drafts > 0 && <span className={s.periodTabDrafts}>{drafts}</span>}
                  </button>
                );
              })}
            </div>
            {can.manage_final_grades && (
              <button
                type="button"
                className="btn"
                onClick={() => {
                  setEditing(null);
                  setPeriodsDialog({ open: true, initialCreate: false });
                }}
              >
                <Icon name="tune" size={16} strokeWidth={2} />
                {t("fg.periodSettings")}
              </button>
            )}
          </div>

          <div className={s.toolbar}>
            <label className="search" style={{ flex: "0 1 260px", background: "var(--surface)" }}>
              <Icon name="search" size={16} />
              <input
                type="search"
                aria-label={t("gb.find")}
                placeholder={t("gb.find")}
                value={q}
                onChange={(e) => setQ(e.target.value)}
              />
            </label>
            <select
              aria-label={t("people.group")}
              className="select"
              style={{ width: "auto", minHeight: 40 }}
              value={group}
              onChange={(e) => setGroup(e.target.value)}
            >
              <option value="all">{t("gb.allStudents")}</option>
              {groups.map((g) => (
                <option key={g} value={g}>
                  {g}
                </option>
              ))}
            </select>
            {can.manage_final_grades && activePeriod && (
              <div className={s.toolbarActions}>
                <button
                  type="button"
                  className="btn"
                  disabled={applySuggested.pending}
                  onClick={() => {
                    setEditing(null);
                    applySuggested.reset();
                    setOverwriteDrafts(false);
                    setApplyOpen(true);
                  }}
                >
                  {t("fg.applySuggested")}
                </button>
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={activeDraftCount === 0 || publishGrades.pending}
                  onClick={() => {
                    setEditing(null);
                    publishGrades.reset();
                    setPublishOpen(true);
                  }}
                >
                  {activeDraftCount > 0 ? t("fg.publishDrafts", { n: activeDraftCount }) : t("fg.publishNone")}
                </button>
              </div>
            )}
          </div>

          {notice && (
            <p role="status" className="alert alert-ok">
              {notice}
            </p>
          )}

          <div className={`card ${s.gridWrap}`}>
            <table className={s.table} aria-label={t("fg.tableLabel")}>
              <thead>
                <tr>
                  <th scope="col" className={s.studentCol}>
                    {t("fg.studentCol")}
                  </th>
                  {periods.map((p) => {
                    const isSelected = activePeriod?.id === p.id;
                    const drafts = periodDraftCount(p.id);
                    return (
                      <th key={p.id} scope="col" className={s.periodColHead} data-active={isSelected || undefined}>
                        <div className={s.periodHeadTop}>
                          <button
                            type="button"
                            className={s.periodTitleBtn}
                            onClick={() => setSelectedPeriodId(p.id)}
                          >
                            {p.title}
                          </button>
                          <span className="tag">{t(`fg.source.${p.source}`)}</span>
                        </div>
                        <div className={s.periodColMeta}>
                          {data.grading_scale === "hundred" && <span>/ {wholePoints(effectiveTarget)}</span>}
                          {data.grading_scale === "hundred" && drafts > 0 && <span> · </span>}
                          {drafts > 0 && <span>{t.plural("fg.unpublishedDrafts", drafts)}</span>}
                        </div>
                      </th>
                    );
                  })}
                </tr>
              </thead>
              <tbody>
                {filteredRows.map((row) => (
                  <tr key={row.user_id}>
                    <th scope="row" className={s.studentCol}>
                      <div className={s.studentCell}>
                        <span aria-hidden="true" className={s.avatar}>
                          {initials(row.name, row.surname)}
                        </span>
                        <div>
                          <span className={`${s.studentName} ${row.former ? s.studentNameFormer : ""}`}>
                            {row.name} {row.surname}
                          </span>
                          {row.former && (
                            <span className={s.formerNote} title={t("fg.formerReadOnly")}>
                              <Icon name="lock" size={12} />
                              {t("fg.formerBadge")}
                            </span>
                          )}
                        </div>
                      </div>
                    </th>
                    {periods.map((period) => {
                      const cell = row.cells.find((c) => c.period_id === period.id);
                      const isEditing = editing?.studentId === row.user_id && editing?.periodId === period.id;
                      const isSelected = activePeriod?.id === period.id;
                      return (
                        <td key={period.id} className={s.gradeCell} data-active={isSelected || undefined}>
                          {isEditing ? (
                            <CellEditor
                              courseId={courseId}
                              period={period}
                              student={row}
                              cell={cell}
                              gradingScale={data.grading_scale}
                              target={effectiveTarget}
                              onClose={() => setEditing(null)}
                            />
                          ) : (
                            <CellDisplay
                              cell={cell}
                              canEdit={can.manage_final_grades && !row.former}
                              onEdit={() => {
                                setSelectedPeriodId(period.id);
                                setEditing({ studentId: row.user_id, periodId: period.id });
                              }}
                              onHistory={() => setHistoryTarget({ student: row, period })}
                            />
                          )}
                        </td>
                      );
                    })}
                  </tr>
                ))}
              </tbody>
            </table>
            {data.rows.length === 0 && <p className="empty">{t("fg.emptyRoster")}</p>}
            {data.rows.length > 0 && filteredRows.length === 0 && <p className="empty">{t("fg.noStudents")}</p>}
          </div>
        </>
      )}

      {periodsDialog.open && (
        <FinalPeriodsDialog
          courseId={courseId}
          periods={periods}
          initialCreate={periodsDialog.initialCreate}
          onClose={() => setPeriodsDialog({ open: false, initialCreate: false })}
        />
      )}

      {applyOpen && activePeriod && (
        <ConfirmDialog
          title={t("fg.applySuggestedTitle", { period: activePeriod.title })}
          confirm={t("fg.applyConfirm")}
          pending={applySuggested.pending}
          error={errorText(applySuggested.error)}
          onClose={() => setApplyOpen(false)}
          onConfirm={() => void handleApplySuggested()}
        >
          <p>{t("fg.applySuggestedBody")}</p>
          <label className="check" style={{ marginTop: 12 }}>
            <input
              type="checkbox"
              checked={overwriteDrafts}
              onChange={(e) => setOverwriteDrafts(e.target.checked)}
            />
            <span>{t("fg.overwriteDrafts")}</span>
          </label>
        </ConfirmDialog>
      )}

      {publishOpen && activePeriod && (
        <ConfirmDialog
          title={t("fg.publishTitle", { period: activePeriod.title })}
          confirm={t("fg.publishConfirm")}
          pending={publishGrades.pending}
          error={errorText(publishGrades.error)}
          onClose={() => setPublishOpen(false)}
          onConfirm={() => void handlePublish()}
        >
          {t("fg.publishBody", { n: activeDraftCount })}
        </ConfirmDialog>
      )}

      {historyTarget && (
        <FinalGradeHistoryDialog
          courseId={courseId}
          period={historyTarget.period}
          student={historyTarget.student}
          onClose={() => setHistoryTarget(null)}
        />
      )}
    </div>
  );
}

function CellDisplay({
  cell,
  canEdit,
  onEdit,
  onHistory,
}: {
  cell: FinalGradeCellDto | undefined;
  canEdit: boolean;
  onEdit: () => void;
  onHistory: () => void;
}) {
  const t = useT();
  const hasPublished = cell?.published_score != null || cell?.published_status != null;
  const hasDraft = cell?.has_unpublished_changes ?? false;
  const unpublishedDrafts = cell?.unpublished_drafts ?? 0;
  const missingSources = cell?.missing_sources ?? 0;

  const sugScore = cell?.suggested_score != null ? wholePoints(cell.suggested_score) : null;
  const rawSug = cell?.raw_suggested ?? null;
  const suggestionText =
    sugScore !== null
      ? rawSug && wholePoints(rawSug) !== sugScore
        ? t("fg.suggestedRaw", { score: sugScore, raw: rawSug })
        : t("fg.suggested", { score: sugScore })
      : null;

  return (
    <div className={s.cellBody}>
      <div className={s.valueRow}>
        {cell?.published_score != null ? (
          <>
            <span className={s.pubScore}>{wholePoints(cell.published_score)}</span>
            <span className={s.pubTag}>{t("fg.published")}</span>
          </>
        ) : cell?.published_status != null ? (
          <>
            <StatusPill tone={statusTone(cell.published_status)}>{t(`fg.status.${cell.published_status}`)}</StatusPill>
            <span className={s.pubTag}>{t("fg.published")}</span>
          </>
        ) : !hasDraft ? (
          <span className={s.emptyGrade}>{t("fg.noGrade")}</span>
        ) : null}
      </div>

      {cell?.published_comment && (
        <p className={s.commentNote} title={cell.published_comment}>
          {cell.published_comment}
        </p>
      )}

      {hasDraft && (
        <div className={s.draftRow}>
          <span className={s.draftBadge}>{t("fg.draftBadge")}</span>
          {cell?.draft_score != null ? (
            <span className={s.draftScore}>{wholePoints(cell.draft_score)}</span>
          ) : cell?.draft_status != null ? (
            <StatusPill tone={statusTone(cell.draft_status)}>{t(`fg.status.${cell.draft_status}`)}</StatusPill>
          ) : (
            <span className={s.emptyGrade}>{t("fg.noGrade")}</span>
          )}
        </div>
      )}

      {hasDraft && cell?.draft_comment && cell.draft_comment !== cell.published_comment && (
        <p className={s.commentNote} title={cell.draft_comment}>
          {cell.draft_comment}
        </p>
      )}

      <div className={s.chipsRow}>
        {suggestionText ? (
          <span className={s.suggestionChip}>
            <span>{suggestionText}</span>
            {cell?.passed != null && (
              <span className="muted">· {t(cell.passed ? "gs.passed" : "gs.failed")}</span>
            )}
          </span>
        ) : (
          !hasPublished &&
          !hasDraft &&
          unpublishedDrafts === 0 &&
          missingSources === 0 && <span className={s.noSuggestion}>{t("fg.noSuggestion")}</span>
        )}

        {unpublishedDrafts > 0 && (
          <span className={s.warnChip} title={t("fg.unpublishedDraftsHint", { n: unpublishedDrafts })}>
            <Icon name="alert" size={13} strokeWidth={2.2} />
            {t.plural("fg.unpublishedDrafts", unpublishedDrafts)}
          </span>
        )}

        {missingSources > 0 && (
          <span className={s.missingChip} title={t("fg.missingSourcesHint")}>
            {t.plural("fg.missingSources", missingSources)}
          </span>
        )}
      </div>

      <div className={s.cellActions}>
        {canEdit && (
          <button type="button" className={s.cellAction} onClick={onEdit}>
            {t("fg.editCell")}
          </button>
        )}
        <button type="button" className={s.cellAction} onClick={onHistory}>
          {t("fg.history")}
        </button>
      </div>
    </div>
  );
}

function CellEditor({
  courseId,
  period,
  student,
  cell,
  gradingScale,
  target,
  onClose,
}: {
  courseId: string;
  period: GradingPeriodDto;
  student: FinalGradeBoardRowDto;
  cell: FinalGradeCellDto | undefined;
  gradingScale: GradingScale;
  target: string;
  onClose: () => void;
}) {
  const t = useT();
  const saveDraft = useSaveFinalGradeDraft(courseId);

  const [kind, setKind] = useState<"numeric" | "status">(cell?.draft_status != null ? "status" : "numeric");
  const [score, setScore] = useState(cell?.draft_score ? wholePoints(cell.draft_score) : "");
  const [status, setStatus] = useState<FinalStatusDto | "">(cell?.draft_status ?? "");
  const [comment, setComment] = useState(cell?.draft_comment ?? "");
  const [localError, setLocalError] = useState<CellValidation>({});

  const serverScoreErr = saveDraft.error?.errors.find((e) => e.field === "score")?.message;
  const serverStatusErr = saveDraft.error?.errors.find((e) => e.field === "status")?.message;
  const serverCommentErr = saveDraft.error?.errors.find((e) => e.field === "comment")?.message;
  const otherServerErr =
    saveDraft.error && !serverScoreErr && !serverStatusErr && !serverCommentErr
      ? errorText(saveDraft.error)
      : undefined;

  async function handleSave(e: React.FormEvent) {
    e.preventDefault();
    saveDraft.reset();
    const validation = validateDraftInputs({
      kind,
      score,
      status,
      comment,
      gradingScale,
      target,
      t,
    });
    setLocalError(validation);
    if (validation.scoreError || validation.commentError) return;

    const trimmedScore = score.trim();
    const trimmedComment = comment.trim();
    const payload =
      kind === "numeric"
        ? {
            score: trimmedScore === "" ? null : trimmedScore,
            status: null,
            comment: trimmedComment === "" ? null : trimmedComment,
          }
        : {
            score: null,
            status: status === "" ? null : status,
            comment: trimmedComment === "" ? null : trimmedComment,
          };

    const saved = await saveDraft.run(period.id, student.user_id, payload);
    if (saved) onClose();
  }

  async function handleClear() {
    saveDraft.reset();
    setLocalError({});
    const saved = await saveDraft.run(period.id, student.user_id, {
      score: null,
      status: null,
      comment: null,
    });
    if (saved) onClose();
  }

  const scoreErr = localError.scoreError ?? serverScoreErr;
  const commentErr = localError.commentError ?? serverCommentErr;

  return (
    <form className={s.editor} onSubmit={(e) => void handleSave(e)} aria-label={`${t("fg.editCell")}: ${student.name} ${student.surname}`}>
      <div className={s.kindSwitch} role="group" aria-label={t("fg.valueKind")}>
        <button
          type="button"
          aria-pressed={kind === "numeric"}
          onClick={() => {
            setKind("numeric");
            setLocalError({});
            saveDraft.reset();
          }}
        >
          {t("fg.kindNumeric")}
        </button>
        <button
          type="button"
          aria-pressed={kind === "status"}
          onClick={() => {
            setKind("status");
            setLocalError({});
            saveDraft.reset();
          }}
        >
          {t("fg.kindStatus")}
        </button>
      </div>

      {kind === "numeric" ? (
        <div className="field" style={{ gap: 4 }}>
          <div className={s.editorRow}>
            <input
              aria-label={t("fg.scoreLabel")}
              className={`input ${s.editorInput}`}
              style={{ flex: "1 1 88px", minWidth: 80 }}
              inputMode={gradingScale === "twelve" ? "numeric" : "decimal"}
              value={score}
              aria-invalid={!!scoreErr}
              onChange={(e) => {
                setScore(e.target.value);
                if (localError.scoreError) setLocalError((prev) => ({ ...prev, scoreError: undefined }));
                if (saveDraft.error) saveDraft.reset();
              }}
            />
            {cell?.suggested_score != null && (
              <button
                type="button"
                className={`btn ${s.btnSm}`}
                onClick={() => {
                  setScore(wholePoints(cell.suggested_score!));
                  setLocalError((prev) => ({ ...prev, scoreError: undefined }));
                }}
              >
                {t("fg.useSuggested", { score: wholePoints(cell.suggested_score) })}
              </button>
            )}
          </div>
          <p className="hint" style={{ fontSize: 12 }}>
            {gradingScale === "twelve"
              ? t("fg.scoreHintTwelve")
              : t("fg.scoreHintHundred", { target: wholePoints(target) })}
          </p>
          {scoreErr && (
            <p role="alert" className="field-error">
              {scoreErr}
            </p>
          )}
        </div>
      ) : (
        <div className="field" style={{ gap: 4 }}>
          <select
            aria-label={t("fg.statusLabel")}
            className={`select ${s.editorSelect}`}
            value={status}
            aria-invalid={!!serverStatusErr}
            onChange={(e) => {
              setStatus(e.target.value as FinalStatusDto | "");
              if (localError.commentError) setLocalError((prev) => ({ ...prev, commentError: undefined }));
              if (saveDraft.error) saveDraft.reset();
            }}
          >
            <option value="">{t("fg.selectStatus")}</option>
            {STATUSES.map((st) => (
              <option key={st} value={st}>
                {t(`fg.status.${st}`)}
              </option>
            ))}
          </select>
          {serverStatusErr && (
            <p role="alert" className="field-error">
              {serverStatusErr}
            </p>
          )}
        </div>
      )}

      <div className="field" style={{ gap: 4 }}>
        <textarea
          aria-label={t("fg.commentLabel")}
          className={`textarea ${s.editorTextarea}`}
          placeholder={t("fg.commentPlaceholder")}
          value={comment}
          aria-invalid={!!commentErr}
          onChange={(e) => {
            setComment(e.target.value);
            if (localError.commentError) setLocalError((prev) => ({ ...prev, commentError: undefined }));
            if (saveDraft.error) saveDraft.reset();
          }}
        />
        {commentErr && (
          <p role="alert" className="field-error">
            {commentErr}
          </p>
        )}
      </div>

      {otherServerErr && (
        <p role="alert" className="alert alert-danger" style={{ padding: "8px 12px", fontSize: 12 }}>
          {otherServerErr}
        </p>
      )}

      <div className={s.editorBtns}>
        <button type="submit" className={`btn btn-primary ${s.btnSm}`} disabled={saveDraft.pending}>
          {t("fg.saveDraft")}
        </button>
        <button type="button" className={`btn ${s.btnSm}`} disabled={saveDraft.pending} onClick={() => void handleClear()}>
          {t("fg.clearCell")}
        </button>
        <button type="button" className={`btn ${s.btnSm}`} onClick={onClose}>
          {t("common.cancel")}
        </button>
      </div>
    </form>
  );
}

function FinalGradeHistoryDialog({
  courseId,
  period,
  student,
  onClose,
}: {
  courseId: string;
  period: GradingPeriodDto;
  student: FinalGradeBoardRowDto;
  onClose: () => void;
}) {
  const t = useT();
  const history = useFinalGradeHistory(courseId, period.id, student.user_id, { enabled: true });

  return (
    <Dialog
      title={t("fg.historyTitle", { student: `${student.name} ${student.surname}` })}
      description={t("fg.historyPeriod", { period: period.title })}
      onClose={onClose}
      width={560}
      actions={
        <button type="button" className="btn btn-primary" onClick={onClose}>
          {t("fg.close")}
        </button>
      }
    >
      {history.isLoading ? (
        <p className="loading" role="status">
          {t("common.loading")}
        </p>
      ) : history.error ? (
        <p role="alert" className="alert alert-danger">
          {errorText(history.error)}
        </p>
      ) : (history.data ?? []).length === 0 ? (
        <p className="muted">{t("fg.noHistory")}</p>
      ) : (
        <ol className={s.historyList}>
          {(history.data ?? []).map((entry) => (
            <li key={entry.id} className={s.historyItem}>
              <div className={s.historyTop}>
                <span className={s.historyAction}>{t(`fg.action.${entry.action}`)}</span>
                <span className={s.historyTime}>{dateTime(entry.at)}</span>
              </div>
              <div className={s.historyValue}>
                {entry.score != null ? (
                  <strong>{wholePoints(entry.score)}</strong>
                ) : entry.status != null ? (
                  <StatusPill tone={statusTone(entry.status)}>{t(`fg.status.${entry.status}`)}</StatusPill>
                ) : (
                  <span className="muted">{t("fg.historyCleared")}</span>
                )}
              </div>
              {entry.comment && <p className={s.historyComment}>{entry.comment}</p>}
              <span className={s.historyActor}>
                {entry.actor ? `${entry.actor.name} ${entry.actor.surname}` : t("fg.historyActorUnknown")}
              </span>
            </li>
          ))}
        </ol>
      )}
    </Dialog>
  );
}
