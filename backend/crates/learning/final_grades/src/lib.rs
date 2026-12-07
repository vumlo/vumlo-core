//! Course grading periods, pure suggestions, and published final grades (ADR-0100).

mod model;
mod repo;
mod routes;
mod service;
mod state;
pub mod suggest;

pub use model::{
    ApplySuggestedResult, ChildPeriodGrade, CreatePeriodInput, ExportFinalGrades, FieldProblem,
    FinalComment, FinalGradeAction, FinalGradeBoard, FinalGradeBoardRow, FinalGradeCell,
    FinalGradeHistoryEntry, FinalGradeInput, FinalScore, FinalStatus, HistoryActor, ModelError,
    MyCourseFinalGrades, MyFinalGradesCourse, Period, PeriodPreset, PeriodSource, PeriodSpec,
    PeriodTitle, PluginPublishedFinalGrade, PublishedFinalGrade, StudentPeriodFinalGrade,
    UpdatePeriodPatch, ValidatedFinalGrade,
};
pub use routes::router;
pub use service::{
    FinalGradesError, apply_preset, apply_suggested, board, copy_periods, create_period,
    delete_period, grade_history, has_final_grades_in_course, init_default_period, list_periods,
    lock_course_periods, me_final_grades, my_final_grades, publish_final_grades,
    published_for_export, published_for_plugin, purge_course, reorder_periods, save_draft,
    update_period,
};
pub use state::FinalGradesState;
pub use suggest::{Suggestion, compute_period_suggestion};
