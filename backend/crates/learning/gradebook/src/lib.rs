//! Grades, publishing and the gradebook read models (ADR-0009, ADR-0015, ADR-0028).

pub mod export;
pub mod layout;
mod model;
mod repo;
mod routes;
mod service;
mod state;

pub use export::{FinalCell, FinalColumn, workbook};
pub use layout::{Entry, GroupDef, Layout, Outcome, Settings};
pub use model::{
    Cell, Column, ColumnStatus, Feedback, FeedbackInput, FieldProblem, GradeInput, GradebookPage,
    GradebookRow, HistoryActor, HistoryEntry, ItemMeta, LayoutView, ModelError, MyGrade, MyWork,
    Progress, PublishedGrade, Score, StaffFacts, Students, TeachingOverview, TodoCounts, WorkEntry,
    WorkFacts, WorkStatus,
};
pub use routes::{api_settings, router, settings_patch};
pub use service::{
    ExportSnapshot, GradebookError, PeriodSuggestionInputs, SettingsPatch, SuggestionAssignment,
    copy_layout, course_pass_mark, course_target, export_snapshot, export_workbook, grade_history,
    gradebook, has_grades_for_assignment, has_grades_in_course, has_grades_in_module, item_meta,
    max_score, my_grades, my_work, period_suggestion_inputs, publish_grades, published_grade,
    published_totals, purge_assignment, purge_course, purge_module, save_auto_grade, save_grade,
    student_next, student_progress, students_with_values, teaching_overview, todo_counts,
    update_settings,
};
pub use state::GradebookState;
