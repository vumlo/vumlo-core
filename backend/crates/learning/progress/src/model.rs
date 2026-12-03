use chrono::{DateTime, Utc};
use sqlx::types::Decimal;
use uuid::Uuid;

use activity::CompletionPolicy;
use common::text_enum;

/// How a course decides whether an active student has completed it (ADR-0099).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompletionMode {
    #[default]
    AllTracked,
    AllTrackedAndPassMark,
    Off,
}
text_enum!(CompletionMode {
    AllTracked => "all_tracked",
    AllTrackedAndPassMark => "all_tracked_and_pass_mark",
    Off => "off",
});

/// Status filter for the staff course progress matrix (ADR-0099).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProgressFilterStatus {
    #[default]
    All,
    Completed,
    InProgress,
    NotStarted,
}

/// Query filters for the staff course progress matrix (ADR-0099).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CourseProgressFilter {
    pub q: Option<String>,
    pub status: ProgressFilterStatus,
}

/// A student's own course progress summary (ADR-0099).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MyProgress {
    pub mode: CompletionMode,
    pub completed_count: i64,
    pub total_count: i64,
    pub course_completed: bool,
    pub completed_at: Option<DateTime<Utc>>,
    pub pass_mark: Option<Decimal>,
    pub current_total: Option<Decimal>,
    pub pass_mark_met: Option<bool>,
}

/// One visible tracked item column in the staff course progress matrix (ADR-0099).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressItem {
    pub id: Uuid,
    pub module_id: Uuid,
    pub title: String,
    pub item_type: String,
    pub completion_policy: CompletionPolicy,
}

/// One student's completion state on one tracked item (ADR-0099).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressCell {
    pub item_id: Uuid,
    pub done: bool,
    pub completed_at: Option<DateTime<Utc>>,
}

/// One active student row in the staff course progress matrix (ADR-0099).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressStudent {
    pub student_id: Uuid,
    pub name: String,
    pub surname: String,
    pub completed_count: i64,
    pub total_count: i64,
    pub course_completed: bool,
    pub completed_at: Option<DateTime<Utc>>,
    pub current_total: Option<Decimal>,
    pub pass_mark_met: Option<bool>,
    pub items: Vec<ProgressCell>,
}

/// The staff course progress matrix (ADR-0099).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CourseProgress {
    pub mode: CompletionMode,
    pub pass_mark: Option<Decimal>,
    pub items: Vec<ProgressItem>,
    pub students: Vec<ProgressStudent>,
}

/// One active student's course progress summary for cross-layer read consumers (ADR-0099).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudentProgressSummary {
    pub student_id: Uuid,
    pub completed_count: i64,
    pub total_count: i64,
    pub course_completed: bool,
    pub completed_at: Option<DateTime<Utc>>,
}

/// Decides whether a student currently satisfies a course's completion criteria (ADR-0099).
pub fn is_course_complete(
    mode: CompletionMode,
    tracked_count: i64,
    completed_count: i64,
    pass_mark: Option<Decimal>,
    current_total: Option<Decimal>,
) -> bool {
    let all_tracked_done = tracked_count > 0 && completed_count >= tracked_count;
    match mode {
        CompletionMode::Off => false,
        CompletionMode::AllTracked => all_tracked_done,
        CompletionMode::AllTrackedAndPassMark => {
            all_tracked_done
                && matches!(
                    (pass_mark, current_total),
                    (Some(mark), Some(total)) if total >= mark
                )
        }
    }
}

/// Whether a student row matches the requested progress status filter (ADR-0099).
pub fn matches_status(
    filter: ProgressFilterStatus,
    course_completed: bool,
    completed_count: i64,
) -> bool {
    match filter {
        ProgressFilterStatus::All => true,
        ProgressFilterStatus::Completed => course_completed,
        ProgressFilterStatus::InProgress => !course_completed && completed_count > 0,
        ProgressFilterStatus::NotStarted => !course_completed && completed_count == 0,
    }
}

#[cfg(test)]
mod tests;
