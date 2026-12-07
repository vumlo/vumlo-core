use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::types::Decimal;
use uuid::Uuid;

use common::text_enum;
use vumlo_config::GradingScale;

use crate::suggest::Suggestion;

const TITLE_MAX_LEN: usize = 100;
const COMMENT_MAX_LEN: usize = 4000;
const TWELVE_MAX: i64 = 12;
const DEFAULT_HUNDRED_TARGET: i64 = 100;

/// How a grading period collects its marks (ADR-0100).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeriodSource {
    WholeCourse,
    Modules,
    Periods,
}
text_enum!(PeriodSource {
    WholeCourse => "whole_course",
    Modules => "modules",
    Periods => "periods",
});

/// Non-numeric final-grade status (ADR-0100).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalStatus {
    NotAttested,
    Exempt,
    Passed,
    Failed,
}
text_enum!(FinalStatus {
    NotAttested => "not_attested",
    Exempt => "exempt",
    Passed => "passed",
    Failed => "failed",
});

/// Built-in period preset for school-mode courses (ADR-0100).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeriodPreset {
    SchoolYear,
    SingleFinal,
}
text_enum!(PeriodPreset {
    SchoolYear => "school_year",
    SingleFinal => "single_final",
});

/// What a final-grade history entry records (ADR-0100).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalGradeAction {
    SaveDraft,
    ApplySuggested,
    Publish,
}
text_enum!(FinalGradeAction {
    SaveDraft => "save_draft",
    ApplySuggested => "apply_suggested",
    Publish => "publish",
});

/// A value that failed final-grade domain validation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelError {
    #[error("must be a whole number from 1 to {TWELVE_MAX}")]
    ScoreTwelve,
    #[error("must be a decimal string from 0 to {target:.2} with at most two decimals")]
    ScoreHundred { target: Decimal },
    #[error("must be 1 to {TITLE_MAX_LEN} characters of plain text")]
    PeriodTitle,
    #[error("must be at most {COMMENT_MAX_LEN} characters of plain text")]
    Comment,
    #[error("cannot set both score and status")]
    ScoreAndStatus,
    #[error("comment requires a score or status")]
    CommentWithoutGrade,
}

/// One rejected field of a final-grade write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldProblem {
    pub field: &'static str,
    pub message: String,
}

/// A trimmed, non-empty period title of at most 100 plain-text characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodTitle(String);

impl PeriodTitle {
    pub fn parse(raw: &str) -> Result<Self, ModelError> {
        let text = raw.trim();
        let plain = !text.chars().any(char::is_control);
        if text.is_empty() || text.chars().count() > TITLE_MAX_LEN || !plain {
            Err(ModelError::PeriodTitle)
        } else {
            Ok(Self(text.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// Plain text comment, trimmed, at most 4000 characters. Newlines, carriage returns and tabs are
/// allowed, other control characters are not. Text that is empty after trimming is no comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalComment(String);

impl FinalComment {
    pub fn parse(raw: &str) -> Result<Option<Self>, ModelError> {
        let text = raw.trim();
        if text.is_empty() {
            return Ok(None);
        }
        let plain = !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'));
        if plain && text.chars().count() <= COMMENT_MAX_LEN {
            Ok(Some(Self(text.to_owned())))
        } else {
            Err(ModelError::Comment)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// A validated numeric final score for the configured grading scale and course target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FinalScore(Decimal);

impl FinalScore {
    pub fn parse(
        raw: &str,
        scale: GradingScale,
        target: Option<Decimal>,
    ) -> Result<Self, ModelError> {
        let hundred_target = target.unwrap_or_else(|| Decimal::from(DEFAULT_HUNDRED_TARGET));
        let Some(value) = activity::parse_decimal(raw) else {
            return Err(match scale {
                GradingScale::Twelve => ModelError::ScoreTwelve,
                GradingScale::Hundred => ModelError::ScoreHundred {
                    target: hundred_target,
                },
            });
        };
        match scale {
            GradingScale::Twelve => {
                if value.fract().is_zero()
                    && value >= Decimal::ONE
                    && value <= Decimal::from(TWELVE_MAX)
                {
                    Ok(Self(value.trunc().normalize()))
                } else {
                    Err(ModelError::ScoreTwelve)
                }
            }
            GradingScale::Hundred => {
                if value >= Decimal::ZERO && value <= hundred_target && value.scale() <= 2 {
                    Ok(Self(value))
                } else {
                    Err(ModelError::ScoreHundred {
                        target: hundred_target,
                    })
                }
            }
        }
    }

    pub fn value(self) -> Decimal {
        self.0
    }
}

/// Raw draft cell values submitted by staff before validation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FinalGradeInput {
    pub score: Option<String>,
    pub status: Option<FinalStatus>,
    pub comment: Option<String>,
}

/// Validated draft cell values ready to persist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedFinalGrade {
    pub score: Option<Decimal>,
    pub status: Option<FinalStatus>,
    pub comment: Option<String>,
}

impl ValidatedFinalGrade {
    pub fn is_empty(&self) -> bool {
        self.score.is_none() && self.status.is_none() && self.comment.is_none()
    }
}

impl FinalGradeInput {
    pub fn validate(
        &self,
        scale: GradingScale,
        target: Option<Decimal>,
    ) -> Result<ValidatedFinalGrade, Vec<FieldProblem>> {
        let mut problems = Vec::new();
        let score = match self.score.as_deref() {
            None => None,
            Some(raw) => match FinalScore::parse(raw, scale, target) {
                Ok(parsed) => Some(parsed.value()),
                Err(error) => {
                    problems.push(FieldProblem {
                        field: "score",
                        message: error.to_string(),
                    });
                    None
                }
            },
        };
        if self.score.is_some() && self.status.is_some() {
            problems.push(FieldProblem {
                field: "status",
                message: ModelError::ScoreAndStatus.to_string(),
            });
        }
        let comment = match self.comment.as_deref() {
            None => None,
            Some(raw) => match FinalComment::parse(raw) {
                Ok(parsed) => parsed.map(FinalComment::into_string),
                Err(error) => {
                    problems.push(FieldProblem {
                        field: "comment",
                        message: error.to_string(),
                    });
                    None
                }
            },
        };
        if self.score.is_none() && self.status.is_none() && comment.is_some() {
            problems.push(FieldProblem {
                field: "comment",
                message: ModelError::CommentWithoutGrade.to_string(),
            });
        }
        if problems.is_empty() {
            Ok(ValidatedFinalGrade {
                score,
                status: self.status,
                comment,
            })
        } else {
            Err(problems)
        }
    }
}

/// Period scope configuration consumed by the pure suggestion engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodSpec {
    pub source: PeriodSource,
    pub module_ids: Vec<Uuid>,
    pub source_period_ids: Vec<Uuid>,
}

/// A course grading period with its mapped module or child-period sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Period {
    pub id: Uuid,
    pub title: String,
    pub position: i32,
    pub source: PeriodSource,
    pub module_ids: Vec<Uuid>,
    pub source_period_ids: Vec<Uuid>,
}

impl Period {
    pub fn spec(&self) -> PeriodSpec {
        PeriodSpec {
            source: self.source,
            module_ids: self.module_ids.clone(),
            source_period_ids: self.source_period_ids.clone(),
        }
    }
}

/// Published final grade of one child period for a student, used by `Periods` rollup suggestions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChildPeriodGrade {
    pub period_id: Uuid,
    pub score: Option<Decimal>,
    pub status: Option<FinalStatus>,
}

/// Input to create a grading period in a course.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatePeriodInput {
    pub title: String,
    pub source: PeriodSource,
    pub module_ids: Vec<Uuid>,
    pub source_period_ids: Vec<Uuid>,
}

/// Patch to update an existing grading period.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdatePeriodPatch {
    pub title: Option<String>,
    pub source: Option<PeriodSource>,
    pub module_ids: Option<Vec<Uuid>>,
    pub source_period_ids: Option<Vec<Uuid>>,
    pub position: Option<i32>,
}

/// Staff view of one `(period, student)` final-grade cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalGradeCell {
    pub period_id: Uuid,
    pub draft_score: Option<Decimal>,
    pub draft_status: Option<FinalStatus>,
    pub draft_comment: Option<String>,
    pub published_score: Option<Decimal>,
    pub published_status: Option<FinalStatus>,
    pub published_comment: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub has_unpublished_changes: bool,
    pub suggestion: Suggestion,
}

/// One student row on the staff final-grades board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalGradeBoardRow {
    pub user_id: Uuid,
    pub name: String,
    pub surname: String,
    pub former: bool,
    pub cells: Vec<FinalGradeCell>,
}

/// Staff final-grades board for one page of students.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalGradeBoard {
    pub periods: Vec<Period>,
    pub grading_scale: GradingScale,
    pub target: Option<Decimal>,
    pub pass_mark: Option<Decimal>,
    pub rows: Vec<FinalGradeBoardRow>,
    pub next: Option<Uuid>,
}

/// Counts of applied and skipped students when bulk-applying suggestions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplySuggestedResult {
    pub applied_count: u32,
    pub skipped_count: u32,
}

/// Who recorded a final-grade change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryActor {
    pub user_id: Uuid,
    pub name: String,
    pub surname: String,
}

/// One row of `final_grades.grade_history`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalGradeHistoryEntry {
    pub id: Uuid,
    pub action: FinalGradeAction,
    pub score: Option<Decimal>,
    pub status: Option<FinalStatus>,
    pub comment: Option<String>,
    pub actor: Option<HistoryActor>,
    pub at: DateTime<Utc>,
}

/// A student's published final grade for one period. Never carries draft fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudentPeriodFinalGrade {
    pub period_id: Uuid,
    pub period_title: String,
    pub position: i32,
    pub source: PeriodSource,
    pub score: Option<Decimal>,
    pub status: Option<FinalStatus>,
    pub comment: Option<String>,
    pub published_at: DateTime<Utc>,
}

/// Caller's published final grades in one course. Never carries draft fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MyCourseFinalGrades {
    pub course_id: Uuid,
    pub grading_scale: GradingScale,
    pub target: Option<Decimal>,
    pub periods: Vec<StudentPeriodFinalGrade>,
}

/// One course's published final grades for `/me/final-grades`. Never carries draft fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MyFinalGradesCourse {
    pub course_id: Uuid,
    pub course_title: String,
    pub course_code: String,
    pub term_name: Option<String>,
    pub former: bool,
    pub grading_scale: GradingScale,
    pub target: Option<Decimal>,
    pub periods: Vec<StudentPeriodFinalGrade>,
}

/// Published final grade value for workbook export. Never carries draft fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedFinalGrade {
    pub score: Option<Decimal>,
    pub status: Option<FinalStatus>,
}

/// Course periods and non-empty published final grades keyed by `(student_id, period_id)` for
/// Stage 2 workbook export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportFinalGrades {
    pub periods: Vec<Period>,
    pub grades: HashMap<(Uuid, Uuid), PublishedFinalGrade>,
}

/// One published non-empty final grade row exposed to `learning::plugin_read` (ADR-0100).
/// Never carries draft fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginPublishedFinalGrade {
    pub period_id: Uuid,
    pub period_title: String,
    pub student_id: Uuid,
    pub score: Option<Decimal>,
    pub status: Option<FinalStatus>,
    pub comment: Option<String>,
    pub published_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests;
