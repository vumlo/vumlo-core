"use client";

import { useEffect, useId, useRef, useState } from "react";
import type { FieldError } from "@/lib/api/client";
import type { CompletionPolicyDto, CompletionPolicyKind, Item } from "@/lib/api/types";
import { useT } from "@/lib/i18n";
import { translate, type MessageKey } from "@/lib/i18n/core";
import { normalizePoints, toCents, wholePoints } from "@/lib/points";

const RESOURCE_POLICIES: readonly CompletionPolicyKind[] = ["none", "marked"];
const NO_SUBMISSION_POLICIES: readonly CompletionPolicyKind[] = ["none", "marked", "graded", "score_at_least"];
const GRADED_POLICIES: readonly CompletionPolicyKind[] = ["none", "marked", "submitted", "graded", "score_at_least"];

const POLICY_LABEL: Record<CompletionPolicyKind, MessageKey> = {
  none: "cp.none",
  marked: "cp.marked",
  submitted: "cp.submitted",
  graded: "cp.graded",
  score_at_least: "cp.scoreAtLeast",
};

const POLICY_DESC: Record<CompletionPolicyKind, MessageKey> = {
  none: "cp.noneDesc",
  marked: "cp.markedDesc",
  submitted: "cp.submittedDesc",
  graded: "cp.gradedDesc",
  score_at_least: "cp.scoreAtLeastDesc",
};

type ProblemLike = {
  status?: unknown;
  title?: unknown;
  detail?: unknown;
  errors?: unknown;
};

function hasNonPositiveMaxPoints(maxPoints: number | string | null | undefined): boolean {
  if (maxPoints == null) return false;
  const raw = String(maxPoints).trim();
  if (!raw) return false;
  const cents = toCents(raw);
  return !Number.isNaN(cents) && cents <= 0;
}

/** Completion policies supported for an activity type (matches backend `activity::Capabilities`). */
export function allowedCompletionPolicies(
  itemType: string,
  maxPoints?: number | string | null,
): readonly CompletionPolicyKind[] {
  let base: readonly CompletionPolicyKind[];
  switch (itemType) {
    case "lecture":
    case "shared_file":
    case "link":
      base = RESOURCE_POLICIES;
      break;
    case "no_submission":
      base = NO_SUBMISSION_POLICIES;
      break;
    case "text":
    case "file":
    case "form":
    case "quiz":
    default:
      base = GRADED_POLICIES;
      break;
  }
  return hasNonPositiveMaxPoints(maxPoints) ? base.filter((k) => k !== "score_at_least") : base;
}

/** Strips `points` unless `kind === "score_at_least"` and omits blank points so the server validates cleanly. */
export function toCompletionPolicyWire(policy: CompletionPolicyDto): CompletionPolicyDto {
  if (policy.kind !== "score_at_least") return { kind: policy.kind };
  const pts = (policy.points ?? "").trim();
  return pts ? { kind: "score_at_least", points: pts } : { kind: "score_at_least" };
}

/** Semantic comparison treating equivalent decimal point strings (e.g. "5" and "5.00") as equal. */
export function sameCompletionPolicy(a: CompletionPolicyDto, b: CompletionPolicyDto): boolean {
  if (a.kind !== b.kind) return false;
  if (a.kind !== "score_at_least") return true;
  const ap = (a.points ?? "").trim();
  const bp = (b.points ?? "").trim();
  if (ap === bp) return true;
  const ac = toCents(ap);
  const bc = toCents(bp);
  return !Number.isNaN(ac) && !Number.isNaN(bc) && ac === bc;
}

/** Returns `{ completion_policy }` only when `draft` differs from `saved`, avoiding redundant progress rechecks. */
export function completionPolicyPatch(
  draft: CompletionPolicyDto,
  saved: CompletionPolicyDto,
): { completion_policy?: CompletionPolicyDto } {
  return sameCompletionPolicy(draft, saved) ? {} : { completion_policy: toCompletionPolicyWire(draft) };
}

function parseMaxPoints(maxPoints: number | string | null | undefined): { maxCents: number; maxLabel: string } | null {
  if (maxPoints == null) return null;
  const raw = String(maxPoints).trim();
  if (!raw) return null;
  const cents = toCents(raw);
  if (Number.isNaN(cents) || cents <= 0) return null;
  return { maxCents: cents, maxLabel: wholePoints(normalizePoints(raw)) };
}

/** Client-side threshold validation matching backend rules (`> 0`, `<= 2` decimals, `<= maxPoints` when known). */
export function validateCompletionPoints(
  points: string | null | undefined,
  maxPoints: number | string | null | undefined,
  touched: boolean,
): string | null {
  const raw = (points ?? "").trim();
  const max = parseMaxPoints(maxPoints);
  const invalidMsg = max
    ? translate("cp.pointsInvalid", { max: max.maxLabel })
    : translate("cp.pointsInvalidPos");
  if (!raw) return touched ? invalidMsg : null;
  if (!/^\d+(\.\d{1,2})?$/.test(raw)) return invalidMsg;
  const cents = toCents(raw);
  if (Number.isNaN(cents) || cents <= 0) return invalidMsg;
  if (max && cents > max.maxCents) return invalidMsg;
  return null;
}

/** True when `policy` is complete and passes client threshold checks for `maxPoints`. */
export function isCompletionPolicySaveable(
  policy: CompletionPolicyDto,
  maxPoints?: number | string | null,
): boolean {
  if (policy.kind !== "score_at_least") return true;
  if (hasNonPositiveMaxPoints(maxPoints)) return false;
  return validateCompletionPoints(policy.points, maxPoints, true) === null;
}

function asFieldErrors(raw: unknown): FieldError[] {
  if (!Array.isArray(raw)) return [];
  return raw.filter(
    (e): e is FieldError =>
      typeof e === "object" &&
      e !== null &&
      typeof (e as FieldError).field === "string" &&
      typeof (e as FieldError).message === "string",
  );
}

/** Extracts inline errors for `completion_policy` (including `409` rule dependency) and `completion_policy.points`. */
export function extractCompletionErrors(
  error: unknown,
  kind: CompletionPolicyKind,
): { policyError: string | null; pointsError: string | null } {
  if (!error) return { policyError: null, pointsError: null };
  if (typeof error === "string") return { policyError: error.trim() || null, pointsError: null };
  if (typeof error !== "object") return { policyError: null, pointsError: null };

  const p = error as ProblemLike;
  const fields = asFieldErrors(p.errors);
  let policyError = fields.find((e) => e.field === "completion_policy")?.message ?? null;
  const pointsFieldError = fields.find((e) => e.field === "completion_policy.points")?.message ?? null;

  if (!policyError && p.status === 409) {
    const detail = typeof p.detail === "string" ? p.detail : "";
    const isRuleConflict =
      /access rule|depends on.*completion|completion.*rule/i.test(detail) ||
      (kind === "none" && !detail && fields.length === 0);
    if (isRuleConflict) policyError = translate("cp.accessRuleConflict");
  }

  if (kind !== "score_at_least") {
    return { policyError: policyError ?? pointsFieldError, pointsError: null };
  }
  return { policyError, pointsError: pointsFieldError };
}

/** True when `error` will already be displayed inline by `CompletionPolicyField`. */
export function isCompletionPolicyError(error: unknown, kind: CompletionPolicyKind): boolean {
  const { policyError, pointsError } = extractCompletionErrors(error, kind);
  return policyError !== null || pointsError !== null;
}

/**
 * Tracks editable `completion_policy` state synced to `item.completion_policy`:
 * resets on `item.id` change or external server updates without clobbering unpushed local edits.
 */
export function useCompletionPolicy(item: Pick<Item, "id" | "completion_policy">) {
  const [policy, setPolicy] = useState<CompletionPolicyDto>(() => item.completion_policy);
  const syncedRef = useRef<{ id: string; policy: CompletionPolicyDto }>({
    id: item.id,
    policy: item.completion_policy,
  });

  useEffect(() => {
    const prev = syncedRef.current;
    if (prev.id !== item.id) {
      syncedRef.current = { id: item.id, policy: item.completion_policy };
      setPolicy(item.completion_policy);
      return;
    }
    if (!sameCompletionPolicy(prev.policy, item.completion_policy)) {
      syncedRef.current = { id: item.id, policy: item.completion_policy };
      setPolicy((curr) => (sameCompletionPolicy(curr, prev.policy) ? item.completion_policy : curr));
    }
  }, [item.id, item.completion_policy]);

  return [policy, setPolicy] as const;
}

/**
 * Tracks the server-saved `completion_policy` across optimistic saves and gates incomplete/invalid
 * `score_at_least` drafts out of autosave until a valid threshold is entered.
 */
export function useAutosaveCompletionPolicy(
  item: Pick<Item, "id" | "completion_policy">,
  draftPolicy: CompletionPolicyDto,
  maxPoints?: number | string | null,
) {
  const [override, setOverride] = useState<{
    id: string;
    from: CompletionPolicyDto;
    to: CompletionPolicyDto;
  } | null>(null);
  const saved =
    override && override.id === item.id && sameCompletionPolicy(item.completion_policy, override.from)
      ? override.to
      : item.completion_policy;
  const effectiveDraft = isCompletionPolicySaveable(draftPolicy, maxPoints) ? draftPolicy : saved;
  const patch = (candidate: CompletionPolicyDto, candidateMaxPoints?: number | string | null) =>
    isCompletionPolicySaveable(candidate, candidateMaxPoints) ? completionPolicyPatch(candidate, saved) : {};
  const markSaved = (updated: Pick<Item, "completion_policy"> | undefined) => {
    if (updated && !sameCompletionPolicy(updated.completion_policy, saved)) {
      setOverride({ id: item.id, from: item.completion_policy, to: updated.completion_policy });
    }
  };
  return { draftPolicy: effectiveDraft, patch, markSaved };
}

export type CompletionPolicyFieldProps = {
  itemType: string;
  maxPoints?: number | string | null;
  value: CompletionPolicyDto;
  onChange: (value: CompletionPolicyDto) => void;
  error?: unknown;
  disabled?: boolean;
};

/** Capability-filtered item completion policy picker with inline `points` threshold and error rendering (ADR-0099). */
export function CompletionPolicyField({
  itemType,
  maxPoints,
  value,
  onChange,
  error,
  disabled,
}: CompletionPolicyFieldProps) {
  const t = useT();
  const baseId = useId();
  const selectId = `${baseId}-kind`;
  const hintId = `${baseId}-hint`;
  const descId = `${baseId}-desc`;
  const policyErrorId = `${baseId}-err`;
  const pointsId = `${baseId}-pts`;
  const pointsHintId = `${baseId}-pts-hint`;
  const pointsErrorId = `${baseId}-pts-err`;
  const [pointsTouched, setPointsTouched] = useState(false);

  const allowed = allowedCompletionPolicies(itemType, maxPoints);
  const options = allowed.includes(value.kind) ? allowed : [...allowed, value.kind];
  const max = parseMaxPoints(maxPoints);
  const { policyError, pointsError: serverPointsError } = extractCompletionErrors(error, value.kind);
  const clientPointsError =
    value.kind === "score_at_least" ? validateCompletionPoints(value.points, maxPoints, pointsTouched) : null;
  const pointsError = serverPointsError ?? clientPointsError;

  function handleKindChange(nextKind: CompletionPolicyKind) {
    setPointsTouched(false);
    if (nextKind === "score_at_least") {
      onChange({ kind: "score_at_least", points: value.kind === "score_at_least" ? (value.points ?? "") : "" });
    } else {
      onChange({ kind: nextKind });
    }
  }

  return (
    <div className="stack" style={{ gap: 12 }}>
      <div className="field">
        <label htmlFor={selectId}>{t("cp.label")}</label>
        <p id={hintId} className="hint">{t("cp.hint")}</p>
        <select
          id={selectId}
          className="select"
          style={policyError ? { boxShadow: "inset 0 0 0 1.5px var(--danger)" } : undefined}
          value={value.kind}
          disabled={disabled}
          aria-invalid={!!policyError}
          aria-describedby={[hintId, descId, policyError ? policyErrorId : null].filter(Boolean).join(" ")}
          onChange={(e) => handleKindChange(e.target.value as CompletionPolicyKind)}
        >
          {options.map((kind) => (
            <option key={kind} value={kind}>{t(POLICY_LABEL[kind])}</option>
          ))}
        </select>
        <p id={descId} className="hint">{t(POLICY_DESC[value.kind])}</p>
        {policyError && (
          <p id={policyErrorId} role="alert" className="field-error">
            {policyError}
          </p>
        )}
      </div>
      {value.kind === "score_at_least" && (
        <div className="field">
          <label htmlFor={pointsId}>{t("cp.points")}</label>
          <input
            id={pointsId}
            className="input"
            style={{ maxWidth: 160 }}
            inputMode="decimal"
            value={value.points ?? ""}
            disabled={disabled}
            aria-invalid={!!pointsError}
            aria-describedby={[max ? pointsHintId : null, pointsError ? pointsErrorId : null].filter(Boolean).join(" ") || undefined}
            onChange={(e) => {
              setPointsTouched(false);
              onChange({ kind: "score_at_least", points: e.target.value });
            }}
            onBlur={() => setPointsTouched(true)}
          />
          {max && (
            <p id={pointsHintId} className="hint">
              {t("cp.pointsHint", { max: max.maxLabel })}
            </p>
          )}
          {pointsError && (
            <p id={pointsErrorId} role="alert" className="field-error">
              {pointsError}
            </p>
          )}
        </div>
      )}
    </div>
  );
}
