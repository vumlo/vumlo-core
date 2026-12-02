use sqlx::types::Decimal;

use super::{CompletionMode, ProgressFilterStatus, is_course_complete, matches_status};

fn dec(raw: &str) -> Decimal {
    raw.parse().expect("valid test decimal")
}

#[test]
fn zero_tracked_items_is_never_complete() {
    assert!(!is_course_complete(
        CompletionMode::AllTracked,
        0,
        0,
        None,
        None
    ));
    assert!(!is_course_complete(
        CompletionMode::AllTrackedAndPassMark,
        0,
        0,
        Some(dec("60")),
        Some(dec("100")),
    ));
    assert!(!is_course_complete(CompletionMode::Off, 0, 0, None, None));
}

#[test]
fn all_tracked_requires_all_visible_tracked_items_completed() {
    assert!(!is_course_complete(
        CompletionMode::AllTracked,
        3,
        0,
        None,
        None
    ));
    assert!(!is_course_complete(
        CompletionMode::AllTracked,
        3,
        2,
        None,
        None
    ));
    assert!(is_course_complete(
        CompletionMode::AllTracked,
        3,
        3,
        None,
        None
    ));
}

#[test]
fn all_tracked_and_pass_mark_requires_both_items_and_pass_mark() {
    let mark = Some(dec("60.00"));
    assert!(!is_course_complete(
        CompletionMode::AllTrackedAndPassMark,
        2,
        1,
        mark,
        Some(dec("80.00")),
    ));
    assert!(!is_course_complete(
        CompletionMode::AllTrackedAndPassMark,
        2,
        2,
        mark,
        Some(dec("59.99")),
    ));
    assert!(is_course_complete(
        CompletionMode::AllTrackedAndPassMark,
        2,
        2,
        mark,
        Some(dec("60.00")),
    ));
    assert!(is_course_complete(
        CompletionMode::AllTrackedAndPassMark,
        2,
        2,
        mark,
        Some(dec("95.50")),
    ));
    assert!(!is_course_complete(
        CompletionMode::AllTrackedAndPassMark,
        2,
        2,
        None,
        Some(dec("95.50")),
    ));
    assert!(!is_course_complete(
        CompletionMode::AllTrackedAndPassMark,
        2,
        2,
        mark,
        None,
    ));
}

#[test]
fn off_mode_is_never_complete() {
    assert!(!is_course_complete(
        CompletionMode::Off,
        3,
        3,
        Some(dec("60.00")),
        Some(dec("100.00")),
    ));
}

#[test]
fn status_filter_matches_expected_buckets() {
    assert!(matches_status(ProgressFilterStatus::All, false, 0));
    assert!(matches_status(ProgressFilterStatus::All, false, 2));
    assert!(matches_status(ProgressFilterStatus::All, true, 3));

    assert!(matches_status(ProgressFilterStatus::Completed, true, 3));
    assert!(!matches_status(ProgressFilterStatus::Completed, false, 3));

    assert!(matches_status(ProgressFilterStatus::InProgress, false, 1));
    assert!(!matches_status(ProgressFilterStatus::InProgress, false, 0));
    assert!(!matches_status(ProgressFilterStatus::InProgress, true, 3));

    assert!(matches_status(ProgressFilterStatus::NotStarted, false, 0));
    assert!(!matches_status(ProgressFilterStatus::NotStarted, false, 1));
    assert!(!matches_status(ProgressFilterStatus::NotStarted, true, 0));
}
