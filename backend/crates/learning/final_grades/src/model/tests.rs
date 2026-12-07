use super::*;

fn d(text: &str) -> Decimal {
    text.parse().expect("valid decimal literal")
}

#[test]
fn enums_round_trip_through_text() {
    for source in [
        PeriodSource::WholeCourse,
        PeriodSource::Modules,
        PeriodSource::Periods,
    ] {
        assert_eq!(source.as_str().parse::<PeriodSource>(), Ok(source));
    }
    assert!("invalid".parse::<PeriodSource>().is_err());

    for status in [
        FinalStatus::NotAttested,
        FinalStatus::Exempt,
        FinalStatus::Passed,
        FinalStatus::Failed,
    ] {
        assert_eq!(status.as_str().parse::<FinalStatus>(), Ok(status));
    }
    assert!("invalid".parse::<FinalStatus>().is_err());

    for preset in [PeriodPreset::SchoolYear, PeriodPreset::SingleFinal] {
        assert_eq!(preset.as_str().parse::<PeriodPreset>(), Ok(preset));
    }
    assert!("invalid".parse::<PeriodPreset>().is_err());

    for action in [
        FinalGradeAction::SaveDraft,
        FinalGradeAction::ApplySuggested,
        FinalGradeAction::Publish,
    ] {
        assert_eq!(action.as_str().parse::<FinalGradeAction>(), Ok(action));
    }
    assert!("invalid".parse::<FinalGradeAction>().is_err());
}

#[test]
fn period_title_trims_bounds_and_forbids_control_chars() {
    assert_eq!(
        PeriodTitle::parse("  Semester 1  ").unwrap().as_str(),
        "Semester 1"
    );
    assert!(PeriodTitle::parse(&"ł".repeat(100)).is_ok());

    for bad in [
        "",
        "   ",
        "\t\n",
        &"ł".repeat(101),
        "Sem\n1",
        "Sem\r1",
        "Sem\t1",
        "Sem\u{0}1",
        "Sem\u{7f}1",
    ] {
        assert_eq!(
            PeriodTitle::parse(bad),
            Err(ModelError::PeriodTitle),
            "{bad:?}"
        );
    }
}

#[test]
fn final_comment_trims_allows_newlines_and_tabs_and_empty_is_none() {
    assert_eq!(
        FinalComment::parse("  Well done!  ")
            .unwrap()
            .unwrap()
            .as_str(),
        "Well done!"
    );
    assert_eq!(
        FinalComment::parse("line1\n\tline2\r\n")
            .unwrap()
            .unwrap()
            .as_str(),
        "line1\n\tline2"
    );
    for empty in ["", "   ", "\n\t\r "] {
        assert_eq!(FinalComment::parse(empty), Ok(None), "{empty:?}");
    }
    assert!(FinalComment::parse(&"ł".repeat(4000)).unwrap().is_some());
    assert_eq!(
        FinalComment::parse(&"ł".repeat(4001)),
        Err(ModelError::Comment)
    );
    for bad in ["a\u{0}b", "a\u{1b}[0m", "a\u{7f}b"] {
        assert_eq!(
            FinalComment::parse(bad),
            Err(ModelError::Comment),
            "{bad:?}"
        );
    }
}

#[test]
fn final_score_twelve_accepts_integers_1_to_12_only() {
    for n in 1..=12 {
        let parsed = FinalScore::parse(&n.to_string(), GradingScale::Twelve, None).unwrap();
        assert_eq!(parsed.value(), Decimal::from(n));
    }
    assert_eq!(
        FinalScore::parse("10.00", GradingScale::Twelve, None)
            .unwrap()
            .value(),
        Decimal::from(10)
    );

    for bad in [
        "0", "0.00", "13", "9.5", "12.01", "-1", "", " 9", "9 ", "+9", "abc", "1e1",
    ] {
        assert_eq!(
            FinalScore::parse(bad, GradingScale::Twelve, None),
            Err(ModelError::ScoreTwelve),
            "{bad:?}"
        );
    }
}

#[test]
fn final_score_hundred_respects_target_and_two_decimals() {
    for ok in ["0", "0.00", "59.99", "84.5", "100", "100.00"] {
        assert!(
            FinalScore::parse(ok, GradingScale::Hundred, None).is_ok(),
            "{ok}"
        );
        assert!(
            FinalScore::parse(ok, GradingScale::Hundred, Some(d("100"))).is_ok(),
            "{ok}"
        );
    }
    for bad in ["100.01", "101", "84.123", "-0.01", "-1", "", " 80", "abc"] {
        assert_eq!(
            FinalScore::parse(bad, GradingScale::Hundred, Some(d("100"))),
            Err(ModelError::ScoreHundred { target: d("100") }),
            "{bad:?}"
        );
    }

    assert_eq!(
        FinalScore::parse("120.00", GradingScale::Hundred, Some(d("120")))
            .unwrap()
            .value(),
        d("120")
    );
    assert_eq!(
        FinalScore::parse("120.01", GradingScale::Hundred, Some(d("120"))),
        Err(ModelError::ScoreHundred { target: d("120") })
    );
}

#[test]
fn final_grade_input_validates_exclusivity_comment_only_and_clearing() {
    // All-null clears cleanly.
    let cleared = FinalGradeInput::default()
        .validate(GradingScale::Twelve, None)
        .unwrap();
    assert!(cleared.is_empty());

    // Blank comment with null score & status also clears cleanly.
    let blank_cleared = FinalGradeInput {
        score: None,
        status: None,
        comment: Some("   \n\t ".into()),
    }
    .validate(GradingScale::Hundred, Some(d("100")))
    .unwrap();
    assert!(blank_cleared.is_empty());

    // Both score and status set fails validation on `status`.
    let both = FinalGradeInput {
        score: Some("10".into()),
        status: Some(FinalStatus::Passed),
        comment: None,
    }
    .validate(GradingScale::Twelve, None)
    .unwrap_err();
    assert_eq!(both.len(), 1);
    assert_eq!(both[0].field, "status");

    // Comment-only without score or status fails validation on `comment`.
    let comment_only = FinalGradeInput {
        score: None,
        status: None,
        comment: Some("Needs retake".into()),
    }
    .validate(GradingScale::Twelve, None)
    .unwrap_err();
    assert_eq!(comment_only.len(), 1);
    assert_eq!(comment_only[0].field, "comment");

    // Empty score string (from `optional_points_text` when JSON number is passed) is rejected.
    let empty_score = FinalGradeInput {
        score: Some(String::new()),
        status: None,
        comment: None,
    }
    .validate(GradingScale::Hundred, Some(d("100")))
    .unwrap_err();
    assert_eq!(empty_score.len(), 1);
    assert_eq!(empty_score[0].field, "score");

    // Valid score + trimmed comment.
    let valid_score = FinalGradeInput {
        score: Some("84.5".into()),
        status: None,
        comment: Some("  Solid work  ".into()),
    }
    .validate(GradingScale::Hundred, Some(d("100")))
    .unwrap();
    assert_eq!(valid_score.score, Some(d("84.5")));
    assert_eq!(valid_score.status, None);
    assert_eq!(valid_score.comment.as_deref(), Some("Solid work"));

    // Valid status + comment.
    let valid_status = FinalGradeInput {
        score: None,
        status: Some(FinalStatus::Exempt),
        comment: Some("Olympiad winner".into()),
    }
    .validate(GradingScale::Twelve, None)
    .unwrap();
    assert_eq!(valid_status.score, None);
    assert_eq!(valid_status.status, Some(FinalStatus::Exempt));
    assert_eq!(valid_status.comment.as_deref(), Some("Olympiad winner"));
}

#[test]
fn period_spec_projects_source_and_scope_ids() {
    let mod_a = Uuid::from_u128(1);
    let period = Period {
        id: Uuid::from_u128(10),
        title: "Semester 1".into(),
        position: 0,
        source: PeriodSource::Modules,
        module_ids: vec![mod_a],
        source_period_ids: vec![],
    };
    assert_eq!(
        period.spec(),
        PeriodSpec {
            source: PeriodSource::Modules,
            module_ids: vec![mod_a],
            source_period_ids: vec![],
        }
    );
}
