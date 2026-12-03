use sqlx::PgPool;
use vumlo_config::GradingScale;

/// What the handlers of `progress` need from the application.
#[derive(Clone)]
pub struct ProgressState {
    pub db: PgPool,
    /// `institution.grading_scale`: `all_tracked_and_pass_mark` requires `hundred`.
    pub grading_scale: GradingScale,
}
