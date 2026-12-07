"use client";

import { useState } from "react";
import { Dialog } from "@/components/Dialog";
import { Icon } from "@/components/Icon";
import { errorText } from "@/lib/api/client";
import { useContentTree } from "@/lib/api/hooks/courses";
import {
  useApplyFinalPeriodPreset,
  useCreateFinalPeriod,
  useDeleteFinalPeriod,
  useReorderFinalPeriods,
  useUpdateFinalPeriod,
} from "@/lib/api/hooks/finalGrades";
import type { GradingPeriodDto, PeriodPresetKind, PeriodSourceDto } from "@/lib/api/types";
import { useT } from "@/lib/i18n";
import s from "./FinalPeriodsDialog.module.css";

type EditorMode =
  | { kind: "list" }
  | { kind: "create" }
  | { kind: "edit"; period: GradingPeriodDto };

const SOURCES: readonly PeriodSourceDto[] = ["whole_course", "modules", "periods"];

/** Staff dialog for managing course grading periods, presets, ordering, and rollup scopes (ADR-0100). */
export function FinalPeriodsDialog({
  courseId,
  periods,
  onClose,
  initialCreate = false,
}: {
  courseId: string;
  periods: GradingPeriodDto[];
  onClose: () => void;
  initialCreate?: boolean;
}) {
  const t = useT();
  const tree = useContentTree(courseId);
  const createPeriod = useCreateFinalPeriod(courseId);
  const applyPreset = useApplyFinalPeriodPreset(courseId);
  const updatePeriod = useUpdateFinalPeriod(courseId);
  const reorderPeriods = useReorderFinalPeriods(courseId);
  const deletePeriod = useDeleteFinalPeriod(courseId);

  const [mode, setMode] = useState<EditorMode>(initialCreate ? { kind: "create" } : { kind: "list" });
  const [confirmDelete, setConfirmDelete] = useState<GradingPeriodDto | null>(null);

  // Form state for create / edit
  const [title, setTitle] = useState("");
  const [source, setSource] = useState<PeriodSourceDto>("whole_course");
  const [moduleIds, setModuleIds] = useState<string[]>([]);
  const [sourcePeriodIds, setSourcePeriodIds] = useState<string[]>([]);
  const [titleError, setTitleError] = useState<string | null>(null);
  const [scopeError, setScopeError] = useState<string | null>(null);

  const topModules = tree.data?.modules ?? [];
  const moduleTitleById = new Map(topModules.map((m) => [m.id, m.title]));
  const periodTitleById = new Map(periods.map((p) => [p.id, p.title]));

  function openCreate() {
    createPeriod.reset();
    updatePeriod.reset();
    setTitle("");
    setSource("whole_course");
    setModuleIds([]);
    setSourcePeriodIds([]);
    setTitleError(null);
    setScopeError(null);
    setConfirmDelete(null);
    setMode({ kind: "create" });
  }

  function openEdit(period: GradingPeriodDto) {
    createPeriod.reset();
    updatePeriod.reset();
    setTitle(period.title);
    setSource(period.source);
    setModuleIds([...period.module_ids]);
    setSourcePeriodIds([...period.source_period_ids]);
    setTitleError(null);
    setScopeError(null);
    setConfirmDelete(null);
    setMode({ kind: "edit", period });
  }

  function backToList() {
    createPeriod.reset();
    updatePeriod.reset();
    setTitleError(null);
    setScopeError(null);
    setMode({ kind: "list" });
  }

  async function handlePreset(preset: PeriodPresetKind) {
    applyPreset.reset();
    await applyPreset.run(preset);
  }

  async function handleMove(index: number, delta: -1 | 1) {
    const nextIndex = index + delta;
    if (nextIndex < 0 || nextIndex >= periods.length) return;
    const ids = periods.map((p) => p.id);
    const current = ids[index]!;
    ids[index] = ids[nextIndex]!;
    ids[nextIndex] = current;
    reorderPeriods.reset();
    await reorderPeriods.run(ids);
  }

  async function handleConfirmDelete() {
    if (!confirmDelete) return;
    deletePeriod.reset();
    const ok = await deletePeriod.run(confirmDelete.id);
    if (ok) setConfirmDelete(null);
  }

  async function handleSaveForm(e: React.FormEvent) {
    e.preventDefault();
    setTitleError(null);
    setScopeError(null);

    const trimmed = title.trim();
    if (trimmed.length === 0 || trimmed.length > 100) {
      setTitleError(t("fg.err.titleRequired"));
      return;
    }
    if (source === "periods" && sourcePeriodIds.length === 0) {
      setScopeError(t("fg.err.rollupNeedsChild"));
      return;
    }

    const nextModules = source === "modules" ? moduleIds : [];
    const nextSources = source === "periods" ? sourcePeriodIds : [];

    if (mode.kind === "create") {
      const created = await createPeriod.run({
        title: trimmed,
        source,
        module_ids: nextModules,
        source_period_ids: nextSources,
      });
      if (created) setMode({ kind: "list" });
      return;
    }

    if (mode.kind === "edit") {
      const updated = await updatePeriod.run(mode.period.id, {
        title: trimmed,
        source,
        module_ids: nextModules,
        source_period_ids: nextSources,
      });
      if (updated) setMode({ kind: "list" });
    }
  }

  function toggleId(list: string[], id: string): string[] {
    return list.includes(id) ? list.filter((x) => x !== id) : [...list, id];
  }

  function describeScope(p: GradingPeriodDto): string {
    if (p.source === "modules") {
      if (p.module_ids.length === 0) return t("fg.selectModules") + ": 0";
      const names = p.module_ids.map((id) => moduleTitleById.get(id)).filter(Boolean);
      return names.length > 0 ? names.join(", ") : `${p.module_ids.length}`;
    }
    if (p.source === "periods") {
      const names = p.source_period_ids.map((id) => periodTitleById.get(id)).filter(Boolean);
      return names.length > 0 ? names.join(", ") : `${p.source_period_ids.length}`;
    }
    return t("fg.sourceDesc.whole_course");
  }

  const editingId = mode.kind === "edit" ? mode.period.id : null;
  const isReferencedByRollup =
    editingId !== null &&
    periods.some((p) => p.id !== editingId && p.source === "periods" && p.source_period_ids.includes(editingId));
  const eligibleChildren = periods.filter((p) => p.source !== "periods" && p.id !== editingId);

  const formMut = mode.kind === "edit" ? updatePeriod : createPeriod;
  const serverTitleErr = formMut.error?.errors.find((e) => e.field === "title")?.message;
  const serverScopeErr = formMut.error?.errors.find(
    (e) => e.field === "module_ids" || e.field === "source_period_ids",
  )?.message;
  const otherFormErr =
    formMut.error && !serverTitleErr && !serverScopeErr ? errorText(formMut.error) : undefined;

  const deleteError =
    deletePeriod.error?.status === 409
      ? t("fg.err.periodDeleteBlocked")
      : errorText(deletePeriod.error);

  const dialogTitle =
    mode.kind === "create"
      ? t("fg.createPeriod")
      : mode.kind === "edit"
        ? t("fg.editPeriod")
        : t("fg.periodSettings");

  return (
    <Dialog
      title={dialogTitle}
      onClose={onClose}
      width={580}
      actions={
        mode.kind === "list" ? (
          <>
            <button type="button" className="btn" onClick={openCreate}>
              <Icon name="plus" size={16} strokeWidth={2} />
              {t("fg.addPeriod")}
            </button>
            <button type="button" className="btn btn-primary" onClick={onClose}>
              {t("fg.close")}
            </button>
          </>
        ) : (
          <>
            <button type="button" className="btn" onClick={backToList}>
              {t("common.cancel")}
            </button>
            <button type="submit" form="fg-period-form" className="btn btn-primary" disabled={formMut.pending}>
              {t("fg.savePeriod")}
            </button>
          </>
        )
      }
    >
      {mode.kind === "list" ? (
        <div className="stack" style={{ gap: "var(--space-4)" }}>
          {periods.length === 0 ? (
            <div className={s.presets}>
              <p className="muted">{t("fg.emptyLead")}</p>
              <button
                type="button"
                className={s.presetCard}
                disabled={applyPreset.pending}
                onClick={() => void handlePreset("school_year")}
              >
                <span className={s.presetTitle}>{t("fg.preset.schoolYear")}</span>
                <span className={s.presetDesc}>{t("fg.preset.schoolYearDesc")}</span>
              </button>
              <button
                type="button"
                className={s.presetCard}
                disabled={applyPreset.pending}
                onClick={() => void handlePreset("single_final")}
              >
                <span className={s.presetTitle}>{t("fg.preset.singleFinal")}</span>
                <span className={s.presetDesc}>{t("fg.preset.singleFinalDesc")}</span>
              </button>
              {applyPreset.error && (
                <p role="alert" className="alert alert-danger">
                  {errorText(applyPreset.error)}
                </p>
              )}
            </div>
          ) : (
            <ul className={s.list}>
              {periods.map((p, index) => (
                <li key={p.id} className={s.item}>
                  <div className={s.itemMain}>
                    <div className={s.itemTop}>
                      <span className={s.itemTitle}>{p.title}</span>
                      <span className="tag">{t(`fg.source.${p.source}`)}</span>
                    </div>
                    <span className={s.itemMeta}>{describeScope(p)}</span>
                  </div>
                  <div className={s.itemActions}>
                    <button
                      type="button"
                      className="icon-btn"
                      aria-label={`${t("fg.moveUp")}: ${p.title}`}
                      title={t("fg.moveUp")}
                      disabled={index === 0 || reorderPeriods.pending}
                      onClick={() => void handleMove(index, -1)}
                    >
                      <Icon name="arrowUp" size={16} />
                    </button>
                    <button
                      type="button"
                      className="icon-btn"
                      aria-label={`${t("fg.moveDown")}: ${p.title}`}
                      title={t("fg.moveDown")}
                      disabled={index === periods.length - 1 || reorderPeriods.pending}
                      onClick={() => void handleMove(index, 1)}
                    >
                      <Icon name="arrowDown" size={16} />
                    </button>
                    <button
                      type="button"
                      className="icon-btn"
                      aria-label={`${t("fg.editPeriod")}: ${p.title}`}
                      title={t("fg.editPeriod")}
                      onClick={() => openEdit(p)}
                    >
                      <Icon name="edit" size={16} />
                    </button>
                    <button
                      type="button"
                      className="icon-btn"
                      aria-label={`${t("fg.deletePeriod")}: ${p.title}`}
                      title={t("fg.deletePeriod")}
                      onClick={() => {
                        deletePeriod.reset();
                        setConfirmDelete(p);
                      }}
                    >
                      <Icon name="trash" size={16} />
                    </button>
                  </div>
                </li>
              ))}
            </ul>
          )}

          {reorderPeriods.error && (
            <p role="alert" className="alert alert-danger">
              {errorText(reorderPeriods.error)}
            </p>
          )}

          {confirmDelete && (
            <div className={s.confirmBox} role="region" aria-label={t("fg.deletePeriod")}>
              <p className={s.confirmTitle}>{t("fg.deletePeriodConfirmTitle", { title: confirmDelete.title })}</p>
              <p className={s.confirmBody}>{t("fg.deletePeriodConfirmBody")}</p>
              {deleteError && (
                <p role="alert" className="alert alert-danger">
                  {deleteError}
                </p>
              )}
              <div className={s.confirmActions}>
                <button
                  type="button"
                  className="btn"
                  onClick={() => {
                    deletePeriod.reset();
                    setConfirmDelete(null);
                  }}
                >
                  {t("common.cancel")}
                </button>
                <button
                  type="button"
                  className="btn btn-danger"
                  disabled={deletePeriod.pending}
                  onClick={() => void handleConfirmDelete()}
                >
                  {t("fg.deletePeriod")}
                </button>
              </div>
            </div>
          )}
        </div>
      ) : (
        <form id="fg-period-form" className={s.form} onSubmit={(e) => void handleSaveForm(e)}>
          <div className="field">
            <label htmlFor="fg-period-title">{t("fg.periodTitle")}</label>
            <input
              id="fg-period-title"
              className="input"
              maxLength={100}
              placeholder={t("fg.periodTitlePlaceholder")}
              value={title}
              aria-invalid={!!(titleError || serverTitleErr)}
              onChange={(e) => {
                setTitle(e.target.value);
                if (titleError) setTitleError(null);
                if (formMut.error) formMut.reset();
              }}
            />
            {(titleError || serverTitleErr) && (
              <p role="alert" className="field-error">
                {titleError ?? serverTitleErr}
              </p>
            )}
          </div>

          <fieldset className={s.sourceList}>
            <legend>{t("fg.sourceLabel")}</legend>
            {SOURCES.map((src) => {
              const disabled = src === "periods" && isReferencedByRollup;
              return (
                <label key={src} className={s.sourceOption}>
                  <input
                    type="radio"
                    name="fg-period-source"
                    value={src}
                    checked={source === src}
                    disabled={disabled}
                    onChange={() => {
                      setSource(src);
                      setScopeError(null);
                      if (formMut.error) formMut.reset();
                    }}
                  />
                  <span className={s.sourceText}>
                    <span className={s.sourceName}>{t(`fg.source.${src}`)}</span>
                    <span className={s.sourceDesc}>{t(`fg.sourceDesc.${src}`)}</span>
                  </span>
                </label>
              );
            })}
          </fieldset>

          {source === "modules" && (
            <div className="field">
              <span className="label">{t("fg.selectModules")}</span>
              {topModules.length === 0 ? (
                <p className="hint">{t("fg.noModules")}</p>
              ) : (
                <div className={s.checkGroup}>
                  {topModules.map((mod) => (
                    <label key={mod.id} className="check">
                      <input
                        type="checkbox"
                        checked={moduleIds.includes(mod.id)}
                        onChange={() => {
                          setModuleIds((prev) => toggleId(prev, mod.id));
                          setScopeError(null);
                        }}
                      />
                      <span>{mod.title}</span>
                    </label>
                  ))}
                </div>
              )}
            </div>
          )}

          {source === "periods" && (
            <div className="field">
              <span className="label">{t("fg.selectPeriods")}</span>
              {eligibleChildren.length === 0 ? (
                <p className="hint">{t("fg.noChildPeriods")}</p>
              ) : (
                <div className={s.checkGroup}>
                  {eligibleChildren.map((child) => (
                    <label key={child.id} className="check">
                      <input
                        type="checkbox"
                        checked={sourcePeriodIds.includes(child.id)}
                        onChange={() => {
                          setSourcePeriodIds((prev) => toggleId(prev, child.id));
                          setScopeError(null);
                        }}
                      />
                      <span>
                        {child.title} <span className="muted">({t(`fg.source.${child.source}`)})</span>
                      </span>
                    </label>
                  ))}
                </div>
              )}
            </div>
          )}

          {(scopeError || serverScopeErr) && (
            <p role="alert" className="field-error">
              {scopeError ?? serverScopeErr}
            </p>
          )}

          {otherFormErr && (
            <p role="alert" className="alert alert-danger">
              {otherFormErr}
            </p>
          )}
        </form>
      )}
    </Dialog>
  );
}
