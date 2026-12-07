//! Course grading periods, pure suggestions, and published final grades (ADR-0100).

mod model;
pub mod suggest;

pub use model::{
    ChildPeriodGrade, FieldProblem, FinalComment, FinalGradeAction, FinalGradeInput, FinalScore,
    FinalStatus, ModelError, Period, PeriodPreset, PeriodSource, PeriodSpec, PeriodTitle,
    ValidatedFinalGrade,
};
pub use suggest::{Suggestion, compute_period_suggestion};
