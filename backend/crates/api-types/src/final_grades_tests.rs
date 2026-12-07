use garde::Validate;
use serde_json::{Value, json};

use super::*;

#[test]
fn period_source_and_final_status_and_preset_serialize_as_snake_case() {
    assert_eq!(
        serde_json::to_value(PeriodSourceDto::WholeCourse).unwrap(),
        json!("whole_course")
    );
    assert_eq!(
        serde_json::to_value(PeriodSourceDto::Modules).unwrap(),
        json!("modules")
    );
    assert_eq!(
        serde_json::to_value(PeriodSourceDto::Periods).unwrap(),
        json!("periods")
    );

    assert_eq!(
        serde_json::to_value(FinalStatusDto::NotAttested).unwrap(),
        json!("not_attested")
    );
    assert_eq!(
        serde_json::to_value(FinalStatusDto::Exempt).unwrap(),
        json!("exempt")
    );
    assert_eq!(
        serde_json::to_value(FinalStatusDto::Passed).unwrap(),
        json!("passed")
    );
    assert_eq!(
        serde_json::to_value(FinalStatusDto::Failed).unwrap(),
        json!("failed")
    );

    assert_eq!(
        serde_json::to_value(PeriodPresetKind::SchoolYear).unwrap(),
        json!("school_year")
    );
    assert_eq!(
        serde_json::to_value(PeriodPresetKind::SingleFinal).unwrap(),
        json!("single_final")
    );

    assert_eq!(
        serde_json::to_value(FinalGradeActionDto::SaveDraft).unwrap(),
        json!("save_draft")
    );
    assert_eq!(
        serde_json::to_value(FinalGradeActionDto::ApplySuggested).unwrap(),
        json!("apply_suggested")
    );
    assert_eq!(
        serde_json::to_value(FinalGradeActionDto::Publish).unwrap(),
        json!("publish")
    );
}

#[test]
fn period_requests_validate_constraints() {
    let create: CreatePeriodRequest = serde_json::from_value(json!({
        "title": "Semester 1",
        "source": "modules",
        "module_ids": [Uuid::nil()]
    }))
    .unwrap();
    assert!(create.validate().is_ok());
    assert!(create.source_period_ids.is_empty());

    let empty_title: CreatePeriodRequest = serde_json::from_value(json!({
        "title": "",
        "source": "whole_course"
    }))
    .unwrap();
    assert!(empty_title.validate().is_err());

    let too_long_title: CreatePeriodRequest = serde_json::from_value(json!({
        "title": "a".repeat(101),
        "source": "whole_course"
    }))
    .unwrap();
    assert!(too_long_title.validate().is_err());

    let preset: ApplyPeriodPresetRequest =
        serde_json::from_value(json!({ "preset": "school_year" })).unwrap();
    assert_eq!(preset.preset, PeriodPresetKind::SchoolYear);
    assert!(preset.validate().is_ok());

    let bad_position: UpdatePeriodRequest =
        serde_json::from_value(json!({ "position": -1 })).unwrap();
    assert!(bad_position.validate().is_err());

    let reorder: ReorderPeriodsRequest =
        serde_json::from_value(json!({ "period_ids": [Uuid::nil()] })).unwrap();
    assert!(reorder.validate().is_ok());
}

#[test]
fn save_final_grade_request_handles_strings_numbers_and_clearing() {
    let cleared: SaveFinalGradeRequest =
        serde_json::from_value(json!({ "score": null, "status": null, "comment": null })).unwrap();
    assert_eq!(
        (&cleared.score, cleared.status, &cleared.comment),
        (&None, None, &None)
    );
    assert!(cleared.validate().is_ok());

    let numeric_rejected: SaveFinalGradeRequest =
        serde_json::from_value(json!({ "score": 10, "status": null, "comment": null })).unwrap();
    assert_eq!(numeric_rejected.score.as_deref(), Some(""));

    let with_status: SaveFinalGradeRequest = serde_json::from_value(json!({
        "score": null,
        "status": "not_attested",
        "comment": "Absent"
    }))
    .unwrap();
    assert_eq!(with_status.status, Some(FinalStatusDto::NotAttested));
    assert!(with_status.validate().is_ok());

    let too_long_comment: SaveFinalGradeRequest = serde_json::from_value(json!({
        "score": "10",
        "comment": "x".repeat(4001)
    }))
    .unwrap();
    assert!(too_long_comment.validate().is_err());
}

#[test]
fn apply_suggested_and_publish_requests_validate_student_limits() {
    let default_apply: ApplySuggestedRequest = serde_json::from_value(json!({})).unwrap();
    assert!(!default_apply.overwrite);
    assert!(default_apply.student_ids.is_none());
    assert!(default_apply.validate().is_ok());

    let over_limit = vec![Uuid::nil(); MAX_PUBLISH_STUDENTS + 1];
    let bad_apply = ApplySuggestedRequest {
        student_ids: Some(over_limit.clone()),
        overwrite: true,
    };
    assert!(bad_apply.validate().is_err());

    let bad_publish = PublishFinalGradesRequest {
        student_ids: Some(over_limit),
    };
    assert!(bad_publish.validate().is_err());

    let apply_resp = ApplySuggestedResponse {
        applied_count: 3,
        skipped_count: 1,
    };
    assert_eq!(
        serde_json::to_value(apply_resp).unwrap(),
        json!({ "applied_count": 3, "skipped_count": 1 })
    );
}

#[test]
fn board_and_cell_flatten_suggestion_fields() {
    let period_id = Uuid::nil();
    let user_id = Uuid::nil();
    let board = FinalGradeBoardResponse {
        periods: vec![GradingPeriodDto {
            id: period_id,
            title: "Final".into(),
            position: 0,
            source: PeriodSourceDto::WholeCourse,
            module_ids: vec![],
            source_period_ids: vec![],
        }],
        grading_scale: GradingScale::Twelve,
        target: None,
        pass_mark: None,
        rows: vec![FinalGradeBoardRowDto {
            user_id,
            name: "Ada".into(),
            surname: "Lovelace".into(),
            former: false,
            cells: vec![FinalGradeCellDto {
                period_id,
                draft_score: Some("10".into()),
                draft_status: None,
                draft_comment: None,
                published_score: None,
                published_status: None,
                published_comment: None,
                published_at: None,
                has_unpublished_changes: true,
                suggestion: FinalGradeSuggestionDto {
                    suggested_score: Some("10".into()),
                    raw_suggested: Some("9.50".into()),
                    passed: None,
                    unpublished_drafts: 1,
                    missing_sources: 0,
                },
            }],
        }],
        next_cursor: None,
    };

    let value = serde_json::to_value(&board).unwrap();
    let cell = &value["rows"][0]["cells"][0];
    assert_eq!(cell["suggested_score"], json!("10"));
    assert_eq!(cell["raw_suggested"], json!("9.50"));
    assert_eq!(cell["unpublished_drafts"], json!(1));
    assert_eq!(cell["missing_sources"], json!(0));
    assert!(cell.get("suggestion").is_none());
}

#[test]
fn student_final_grade_dtos_never_contain_draft_fields() {
    let period_id = Uuid::nil();
    let course_id = Uuid::nil();
    let entry = StudentPeriodFinalGradeDto {
        period_id,
        period_title: "Semester 1".into(),
        position: 0,
        source: PeriodSourceDto::Modules,
        score: Some("11".into()),
        status: None,
        comment: Some("Well done".into()),
        published_at: DateTime::UNIX_EPOCH,
    };
    let course_resp = MyCourseFinalGradesResponse {
        course_id,
        grading_scale: GradingScale::Twelve,
        target: None,
        periods: vec![entry.clone()],
    };
    let my_resp = MyFinalGradesResponse {
        courses: vec![MyFinalGradesCourseEntryDto {
            course_id,
            course_title: "Algebra".into(),
            course_code: "MATH-1".into(),
            term_name: Some("Fall 2026".into()),
            former: false,
            grading_scale: GradingScale::Twelve,
            target: None,
            periods: vec![entry],
        }],
    };
    let s1 = serde_json::to_string(&course_resp).unwrap();
    let s2 = serde_json::to_string(&my_resp).unwrap();
    assert!(!s1.contains("draft"));
    assert!(!s2.contains("draft"));

    let history = FinalGradeHistoryEntryDto {
        id: Uuid::nil(),
        action: FinalGradeActionDto::Publish,
        score: Some("11".into()),
        status: None,
        comment: None,
        actor: Some(GradeActor {
            user_id: Uuid::nil(),
            name: "T".into(),
            surname: "S".into(),
        }),
        at: DateTime::UNIX_EPOCH,
    };
    let h_val: Value = serde_json::to_value(&history).unwrap();
    assert_eq!(h_val["action"], json!("publish"));
}
