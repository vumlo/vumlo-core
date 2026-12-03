//! The flows of the learning domain (ADR-0065, ADR-0093): what needs several of `teaching`,
//! `content`, `assessment` and `gradebook` (a person with their courses, a course's cards and
//! lifecycle, items, submissions, the file check, the facts, plugin reads, the scheduler). It owns
//! no schema; each submodule exposes only its `mod.rs`.

pub mod audit;
pub mod courses;
mod enrollment;
mod error;
pub mod facts;
pub mod files;
pub mod groups;
pub mod items;
pub mod people;
pub mod plugin_read;
mod progress_recheck;
mod quiz_grade;
pub mod reports;
pub mod schedule;
mod state;
pub mod submissions;

pub use error::LearningError;
pub use facts::rebuild_facts;
pub use state::LearningState;

/// The outbox handlers of the flows (ADR-0075, ADR-0099), for the composition root to pass to
/// `events::run_worker` and for tests that drive the outbox by hand.
pub fn event_handlers(pool: sqlx::PgPool, scale: vumlo_config::GradingScale) -> events::Handlers {
    enrollment::event_handlers(pool.clone()).merge(progress_recheck::event_handlers(pool, scale))
}

/// The synchronous subscribers of the flows (ADR-0093), for the composition root to install with
/// `events::install`: each runs inside the transaction of the change that emitted its event.
/// The order is the order of the locks: a submit takes the grade row (the quiz grade) before the
/// facts of the pair, as publishing a grade does.
pub fn subscribers() -> events::Subscribers {
    quiz_grade::subscribers().merge(facts::subscribers())
}

#[cfg(test)]
mod progress_tests;
#[cfg(test)]
mod tests;
