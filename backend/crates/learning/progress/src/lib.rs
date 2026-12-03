//! Course completion settings, live course completion state, and progress views (ADR-0099).

mod model;
mod repo;
mod routes;
mod service;
mod state;

pub use model::{
    CompletionMode, CourseProgress, CourseProgressFilter, MyProgress, ProgressCell,
    ProgressFilterStatus, ProgressItem, ProgressStudent, StudentProgressSummary,
    is_course_complete,
};
pub use routes::router;
pub use service::{
    ProgressError, copy_settings, course_mode, course_progress, evaluate_student,
    get_completion_settings, has_pass_mark_mode, lock_settings, my_progress, purge_course,
    rebuild_course, recheck_course, student_progress_page, update_completion_settings,
};
pub use state::ProgressState;
