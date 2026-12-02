use serde_json::json;

use super::*;

#[test]
fn completion_mode_serializes_as_snake_case() {
    assert_eq!(
        serde_json::to_value(CompletionMode::AllTracked).unwrap(),
        json!("all_tracked")
    );
    assert_eq!(
        serde_json::to_value(CompletionMode::AllTrackedAndPassMark).unwrap(),
        json!("all_tracked_and_pass_mark")
    );
    assert_eq!(
        serde_json::to_value(CompletionMode::Off).unwrap(),
        json!("off")
    );
}

#[test]
fn progress_filter_status_serializes_as_snake_case() {
    assert_eq!(
        serde_json::to_value(ProgressFilterStatus::All).unwrap(),
        json!("all")
    );
    assert_eq!(
        serde_json::to_value(ProgressFilterStatus::Completed).unwrap(),
        json!("completed")
    );
    assert_eq!(
        serde_json::to_value(ProgressFilterStatus::InProgress).unwrap(),
        json!("in_progress")
    );
    assert_eq!(
        serde_json::to_value(ProgressFilterStatus::NotStarted).unwrap(),
        json!("not_started")
    );
}

#[test]
fn my_progress_and_matrix_match_spec_json_shapes() {
    let my = MyProgress {
        mode: CompletionMode::AllTracked,
        completed_count: 4,
        total_count: 6,
        course_completed: false,
        completed_at: None,
        pass_mark: None,
        current_total: None,
        pass_mark_met: None,
    };
    assert_eq!(
        serde_json::to_value(&my).unwrap(),
        json!({
            "mode": "all_tracked",
            "completed_count": 4,
            "total_count": 6,
            "course_completed": false,
            "completed_at": null,
            "pass_mark": null,
            "current_total": null,
            "pass_mark_met": null,
        })
    );

    let item_id = Uuid::nil();
    let module_id = Uuid::nil();
    let student_id = Uuid::nil();
    let matrix = CourseProgressMatrix {
        mode: CompletionMode::AllTracked,
        pass_mark: None,
        items: vec![ProgressItemColumn {
            id: item_id,
            module_id,
            title: "Quiz 1".into(),
            item_type: "quiz".into(),
            completion_policy: CompletionPolicyDto {
                kind: CompletionPolicyKind::Submitted,
                points: None,
            },
        }],
        students: vec![ProgressStudentRow {
            student_id,
            name: "Ada".into(),
            surname: "Lovelace".into(),
            completed_count: 1,
            total_count: 1,
            course_completed: true,
            completed_at: Some(DateTime::UNIX_EPOCH),
            current_total: None,
            pass_mark_met: None,
            items: vec![ProgressCell {
                item_id,
                done: true,
                completed_at: Some(DateTime::UNIX_EPOCH),
            }],
        }],
    };
    let value = serde_json::to_value(&matrix).unwrap();
    assert_eq!(value["mode"], json!("all_tracked"));
    assert_eq!(value["pass_mark"], json!(null));
    assert_eq!(value["items"][0]["item_type"], json!("quiz"));
    assert_eq!(
        value["items"][0]["completion_policy"],
        json!({ "kind": "submitted" })
    );
    assert_eq!(value["students"][0]["items"][0]["done"], json!(true));
}

#[test]
fn completion_settings_and_query_roundtrip() {
    let dto = CompletionSettingsDto {
        mode: CompletionMode::AllTrackedAndPassMark,
    };
    assert_eq!(
        serde_json::to_value(dto).unwrap(),
        json!({ "mode": "all_tracked_and_pass_mark" })
    );
    let req: UpdateCompletionSettingsRequest =
        serde_json::from_value(json!({ "mode": "off" })).unwrap();
    assert_eq!(req.mode, CompletionMode::Off);
    assert!(req.validate().is_ok());

    let query: CourseProgressQuery =
        serde_json::from_value(json!({ "q": "ada", "status": "in_progress" })).unwrap();
    assert_eq!(query.q.as_deref(), Some("ada"));
    assert_eq!(query.status, Some(ProgressFilterStatus::InProgress));
    assert!(query.validate().is_ok());
}

#[test]
fn plugin_student_progress_matches_spec_json_shape() {
    let student_id = Uuid::nil();
    let row = PluginStudentProgress {
        student_id,
        completed_count: 3,
        total_count: 5,
        course_completed: false,
        completed_at: None,
    };
    let roundtrip: PluginStudentProgress =
        serde_json::from_value(serde_json::to_value(&row).unwrap()).unwrap();
    assert_eq!(roundtrip.student_id, student_id);
    assert_eq!(roundtrip.completed_count, 3);
    assert_eq!(roundtrip.total_count, 5);
    assert!(!roundtrip.course_completed);
    assert_eq!(roundtrip.completed_at, None);
    assert_eq!(
        serde_json::to_value(&row).unwrap(),
        json!({
            "student_id": student_id,
            "completed_count": 3,
            "total_count": 5,
            "course_completed": false,
            "completed_at": null,
        })
    );
}
