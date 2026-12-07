use sqlx::PgPool;
use vumlo_config::{GradingScale, InstitutionMode};

/// What the handlers of `final_grades` need from the application.
#[derive(Clone)]
pub struct FinalGradesState {
    pub db: PgPool,
    pub grading_scale: GradingScale,
    pub mode: InstitutionMode,
}
