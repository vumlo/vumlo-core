//! Pure, zero-SQL suggestion engine for final grades (ADR-0100).

use std::collections::{HashMap, HashSet};

use sqlx::types::Decimal;
use uuid::Uuid;

use gradebook::{Entry, GroupDef, PeriodSuggestionInputs, Settings, SuggestionAssignment, layout};
use vumlo_config::GradingScale;

pub use crate::model::{ChildPeriodGrade, PeriodSpec};
use crate::model::{FinalStatus, PeriodSource};

const TWELVE_MAX: i64 = 12;

/// Computed suggestion for one `(period, student)` cell from published marks only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Suggestion {
    pub suggested_score: Option<Decimal>,
    pub raw_suggested: Option<Decimal>,
    pub passed: Option<bool>,
    pub unpublished_drafts: u32,
    pub missing_sources: u32,
}

/// Half-up integer rounding (`MidpointAwayFromZero`) on `sqlx::types::Decimal`.
fn round_half_up_int(value: Decimal) -> Decimal {
    let trunc = value.trunc();
    let fract = value.fract();
    let half = Decimal::new(5, 1);
    if fract >= half {
        (trunc + Decimal::ONE).normalize()
    } else if fract <= -half {
        (trunc - Decimal::ONE).normalize()
    } else {
        trunc.normalize()
    }
}

/// Half-up two-decimal rounding (`MidpointAwayFromZero`) on `sqlx::types::Decimal`.
fn round_half_up_2dp(value: Decimal) -> Decimal {
    let rounded = if value.scale() <= 2 {
        value
    } else {
        let int_part = value.trunc();
        let fract_scaled = value.fract() * Decimal::from(100);
        let hundredths = round_half_up_int(fract_scaled) / Decimal::from(100);
        int_part + hundredths
    };
    with_scale_2(rounded)
}

fn with_scale_2(mut value: Decimal) -> Decimal {
    if value.scale() < 2 && value.abs() <= Decimal::from(1_000_000_000_000_i64) {
        value.rescale(2);
    }
    value
}

fn scale_suggested_score(scale: GradingScale, raw: Decimal, target: Decimal) -> Decimal {
    match scale {
        GradingScale::Twelve => {
            round_half_up_int(raw).clamp(Decimal::ONE, Decimal::from(TWELVE_MAX))
        }
        GradingScale::Hundred => {
            let capped = round_half_up_int(raw).min(target);
            if capped.fract().is_zero() {
                capped.normalize()
            } else {
                capped
            }
        }
    }
}

fn average_suggestion(
    scale: GradingScale,
    values: &[Decimal],
    settings: &Settings,
    unpublished_drafts: u32,
    missing_sources: u32,
) -> Suggestion {
    if values.is_empty() {
        return Suggestion {
            suggested_score: None,
            raw_suggested: None,
            passed: None,
            unpublished_drafts,
            missing_sources,
        };
    }
    let sum = values.iter().copied().fold(Decimal::ZERO, |acc, v| acc + v);
    let raw = round_half_up_2dp(sum / Decimal::from(values.len()));
    let suggested = scale_suggested_score(scale, raw, settings.target);
    let passed = match scale {
        GradingScale::Twelve => None,
        GradingScale::Hundred => settings.pass_mark.map(|mark| raw >= mark),
    };
    Suggestion {
        suggested_score: Some(suggested),
        raw_suggested: Some(raw),
        passed,
        unpublished_drafts,
        missing_sources,
    }
}

fn scoped_assignments<'a>(
    period: &PeriodSpec,
    assignments: &'a [SuggestionAssignment],
) -> Vec<&'a SuggestionAssignment> {
    match period.source {
        PeriodSource::WholeCourse => assignments.iter().collect(),
        PeriodSource::Modules => {
            let module_set: HashSet<Uuid> = period.module_ids.iter().copied().collect();
            assignments
                .iter()
                .filter(|a| module_set.contains(&a.top_module_id))
                .collect()
        }
        PeriodSource::Periods => Vec::new(),
    }
}

fn count_unpublished_drafts(
    student_id: Uuid,
    inputs: &PeriodSuggestionInputs,
    scoped: &[&SuggestionAssignment],
) -> u32 {
    let Some(drafts) = inputs.unpublished_draft_assignments.get(&student_id) else {
        return 0;
    };
    let in_scope: HashSet<Uuid> = scoped.iter().map(|a| a.assignment_id).collect();
    let unique_drafts: HashSet<Uuid> = drafts
        .iter()
        .copied()
        .filter(|id| in_scope.contains(id))
        .collect();
    u32::try_from(unique_drafts.len()).unwrap_or(u32::MAX)
}

fn compute_hundred_assignments(
    period: &PeriodSpec,
    student_id: Uuid,
    inputs: &PeriodSuggestionInputs,
    scoped: &[&SuggestionAssignment],
    unpublished_drafts: u32,
) -> Suggestion {
    if period.source == PeriodSource::Modules && scoped.is_empty() {
        return Suggestion {
            suggested_score: None,
            raw_suggested: None,
            passed: None,
            unpublished_drafts,
            missing_sources: 0,
        };
    }
    let entries: Vec<Entry> = scoped
        .iter()
        .map(|a| Entry {
            assignment_id: a.assignment_id,
            max_points: a.max_points,
            is_bonus: a.is_bonus,
            group: a.group_key,
            score: inputs
                .published_scores
                .get(&(student_id, a.assignment_id))
                .copied(),
        })
        .collect();
    let active_groups: HashSet<Uuid> = entries.iter().filter_map(|e| e.group).collect();
    let scoped_defs: Vec<GroupDef> = inputs
        .groups
        .iter()
        .filter(|def| active_groups.contains(&def.key))
        .cloned()
        .collect();
    let outcome = layout::compute(&inputs.settings, &scoped_defs, &entries);
    let raw = round_half_up_2dp(outcome.total);
    let suggested = scale_suggested_score(GradingScale::Hundred, raw, inputs.settings.target);
    Suggestion {
        suggested_score: Some(suggested),
        raw_suggested: Some(raw),
        passed: outcome.passed,
        unpublished_drafts,
        missing_sources: 0,
    }
}

fn compute_periods_rollup(
    scale: GradingScale,
    period: &PeriodSpec,
    settings: &Settings,
    child_published: &[ChildPeriodGrade],
    child_drafts: u32,
) -> Suggestion {
    let by_id: HashMap<Uuid, &ChildPeriodGrade> = child_published
        .iter()
        .map(|child| (child.period_id, child))
        .collect();
    let mut included = Vec::new();
    let mut missing_sources = 0u32;
    for &child_id in &period.source_period_ids {
        match by_id.get(&child_id) {
            Some(child) if child.status == Some(FinalStatus::Exempt) => {}
            Some(child) => {
                if let Some(score) = child.score {
                    included.push(score);
                } else {
                    missing_sources += 1;
                }
            }
            None => {
                missing_sources += 1;
            }
        }
    }
    if missing_sources > 0 || included.is_empty() {
        return Suggestion {
            suggested_score: None,
            raw_suggested: None,
            passed: None,
            unpublished_drafts: child_drafts,
            missing_sources,
        };
    }
    average_suggestion(scale, &included, settings, child_drafts, 0)
}

/// Computes a deterministic suggestion for one `(period, student)` from published marks only.
pub fn compute_period_suggestion(
    scale: GradingScale,
    period: &PeriodSpec,
    student_id: Uuid,
    inputs: &PeriodSuggestionInputs,
    child_published: &[ChildPeriodGrade],
    child_drafts: u32,
) -> Suggestion {
    if period.source == PeriodSource::Periods {
        return compute_periods_rollup(
            scale,
            period,
            &inputs.settings,
            child_published,
            child_drafts,
        );
    }

    let scoped = scoped_assignments(period, &inputs.assignments);
    let unpublished_drafts = count_unpublished_drafts(student_id, inputs, &scoped);

    match scale {
        GradingScale::Twelve => {
            let scores: Vec<Decimal> = scoped
                .iter()
                .filter_map(|a| {
                    inputs
                        .published_scores
                        .get(&(student_id, a.assignment_id))
                        .copied()
                })
                .collect();
            average_suggestion(scale, &scores, &inputs.settings, unpublished_drafts, 0)
        }
        GradingScale::Hundred => {
            compute_hundred_assignments(period, student_id, inputs, &scoped, unpublished_drafts)
        }
    }
}

#[cfg(test)]
mod tests;
