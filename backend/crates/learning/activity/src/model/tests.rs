//! The data of the contract and the defaults of the traits.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use uuid::Uuid;

use super::*;
use crate::{Claims, EffectiveProfiles, Stage, ValidContent};

#[test]
fn completion_policy_table() {
    for bits in 0..8u8 {
        let progress = Progress {
            submitted: bits & 1 != 0,
            graded: bits & 2 != 0,
            marked: bits & 4 != 0,
            published_score: None,
        };
        assert_eq!(
            CompletionPolicy::SubmittedOrGraded.is_met(progress),
            progress.submitted || progress.graded,
            "{progress:?}"
        );
        assert_eq!(
            CompletionPolicy::Graded.is_met(progress),
            progress.graded,
            "{progress:?}"
        );
    }
}

#[test]
fn marking_alone_meets_no_policy() {
    let marked = Progress {
        marked: true,
        ..Progress::default()
    };
    assert!(!CompletionPolicy::SubmittedOrGraded.is_met(marked));
    assert!(!CompletionPolicy::Graded.is_met(marked));
}

#[test]
fn completion_policies_evaluate_progress() {
    let threshold = Decimal::from(75);
    assert!(!CompletionPolicy::None.is_tracked());
    assert!(CompletionPolicy::Marked.is_tracked());
    assert!(CompletionPolicy::SubmittedOrGraded.is_tracked());
    assert!(CompletionPolicy::Graded.is_tracked());
    assert!(CompletionPolicy::ScoreAtLeast(threshold).is_tracked());

    for bits in 0..8u8 {
        for score in [None, Some(74), Some(75), Some(80)] {
            let progress = Progress {
                submitted: bits & 1 != 0,
                graded: bits & 2 != 0,
                marked: bits & 4 != 0,
                published_score: score.map(Decimal::from),
            };
            assert!(!CompletionPolicy::None.is_met(progress), "{progress:?}");
            assert_eq!(
                CompletionPolicy::Marked.is_met(progress),
                progress.marked,
                "{progress:?}"
            );
            assert_eq!(
                CompletionPolicy::SubmittedOrGraded.is_met(progress),
                progress.submitted || progress.graded,
                "{progress:?}"
            );
            assert_eq!(
                CompletionPolicy::Graded.is_met(progress),
                progress.graded,
                "{progress:?}"
            );
            assert_eq!(
                CompletionPolicy::ScoreAtLeast(threshold).is_met(progress),
                matches!(score, Some(75 | 80)),
                "{progress:?}"
            );
        }
    }
}

#[test]
fn completion_policies_check_capabilities() {
    let min_score = CompletionPolicy::ScoreAtLeast(Decimal::from(75));

    let resource = Capabilities {
        graded: false,
        submissions: false,
        auto_graded: false,
    };
    assert!(CompletionPolicy::None.allows(resource));
    assert!(CompletionPolicy::Marked.allows(resource));
    assert!(!CompletionPolicy::SubmittedOrGraded.allows(resource));
    assert!(!CompletionPolicy::Graded.allows(resource));
    assert!(!min_score.allows(resource));

    let graded_only = Capabilities {
        graded: true,
        submissions: false,
        auto_graded: false,
    };
    assert!(CompletionPolicy::None.allows(graded_only));
    assert!(CompletionPolicy::Marked.allows(graded_only));
    assert!(!CompletionPolicy::SubmittedOrGraded.allows(graded_only));
    assert!(CompletionPolicy::Graded.allows(graded_only));
    assert!(min_score.allows(graded_only));

    let graded_with_submissions = Capabilities {
        graded: true,
        submissions: true,
        auto_graded: false,
    };
    assert!(CompletionPolicy::None.allows(graded_with_submissions));
    assert!(CompletionPolicy::Marked.allows(graded_with_submissions));
    assert!(CompletionPolicy::SubmittedOrGraded.allows(graded_with_submissions));
    assert!(CompletionPolicy::Graded.allows(graded_with_submissions));
    assert!(min_score.allows(graded_with_submissions));
}

#[test]
fn a_config_error_displays_its_text() {
    assert_eq!(ConfigError::new("x").to_string(), "x");
}

/// Implements only what has no default: the three tiers down to a submission that nothing scores.
struct Minimal;

impl ActivityType for Minimal {
    fn id(&self) -> &'static str {
        "minimal"
    }

    fn default_completion(&self) -> CompletionPolicy {
        CompletionPolicy::Graded
    }

    fn graded(&self) -> Option<&dyn Graded> {
        Some(self)
    }
}

impl Graded for Minimal {
    fn validate_config(
        &self,
        _config: &Map<String, Value>,
        _profiles: &EffectiveProfiles,
    ) -> Result<(), ConfigError> {
        Ok(())
    }

    fn submissions(&self) -> Option<&dyn Submissions> {
        Some(self)
    }
}

impl Submissions for Minimal {
    fn validate_submission(
        &self,
        _config: &Map<String, Value>,
        _content: &Value,
        _stage: Stage,
        _profiles: &EffectiveProfiles,
    ) -> Result<ValidContent, DocumentErrors> {
        Ok(ValidContent::new(Map::new(), true))
    }

    fn claims(&self, _config: &Map<String, Value>, _content: &Map<String, Value>) -> Claims {
        Claims::default()
    }

    fn auto_grading(&self) -> Option<&dyn AutoGrading> {
        None
    }
}

static MINIMAL: Minimal = Minimal;

#[test]
fn the_hooks_default_to_nothing_and_the_traits_are_object_safe() {
    let kind: &'static dyn ActivityType = &MINIMAL;
    let graded = kind.graded().expect("a graded type");
    let submissions = graded.submissions().expect("a type with submissions");
    let none = Map::new();
    assert_eq!(kind.id(), "minimal");
    assert_eq!(graded.points_total(&none), None);
    assert_eq!(graded.student_config(&none), none);
    assert_eq!(graded.structure(&none), None);
    assert_eq!(graded.config_file_refs(&none), Ok(Vec::new()));
    assert_eq!(
        submissions.submission_file_refs(&none, &none),
        Ok(Vec::new())
    );
    assert_eq!(
        submissions.check_file_names(&none, &none, &BTreeMap::<Uuid, String>::new()),
        Ok(())
    );
    let mut config = Map::new();
    config.insert("k".to_owned(), Value::Null);
    graded.strip_computed(&mut config);
    assert_eq!(config.len(), 1);
}

#[test]
fn the_capabilities_follow_the_tiers_a_type_has() {
    assert_eq!(
        MINIMAL.capabilities(),
        Capabilities {
            graded: true,
            submissions: true,
            auto_graded: false,
        }
    );
}
