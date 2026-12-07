use std::collections::HashMap;

use gradebook::{GroupDef, Layout, Settings, SuggestionAssignment};

use super::*;
use crate::model::{FinalStatus, PeriodSource};

fn d(text: &str) -> Decimal {
    text.parse().expect("valid decimal literal")
}

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn assignment(
    assignment_id: u128,
    top_module_id: u128,
    group_key: Option<Uuid>,
    max_points: &str,
    is_bonus: bool,
) -> SuggestionAssignment {
    SuggestionAssignment {
        assignment_id: id(assignment_id),
        top_module_id: id(top_module_id),
        group_key,
        max_points: d(max_points),
        is_bonus,
    }
}

fn whole_course() -> PeriodSpec {
    PeriodSpec {
        source: PeriodSource::WholeCourse,
        module_ids: vec![],
        source_period_ids: vec![],
    }
}

fn modules_period(mods: &[u128]) -> PeriodSpec {
    PeriodSpec {
        source: PeriodSource::Modules,
        module_ids: mods.iter().copied().map(id).collect(),
        source_period_ids: vec![],
    }
}

fn rollup_period(children: &[u128]) -> PeriodSpec {
    PeriodSpec {
        source: PeriodSource::Periods,
        module_ids: vec![],
        source_period_ids: children.iter().copied().map(id).collect(),
    }
}

#[test]
fn half_up_rounding_helpers_use_midpoint_away_from_zero() {
    assert_eq!(round_half_up_int(d("9.5")), d("10"));
    assert_eq!(round_half_up_int(d("9.49")), d("9"));
    assert_eq!(round_half_up_int(d("84.50")), d("85"));
    assert_eq!(round_half_up_int(d("0.5")), d("1"));
    assert_eq!(round_half_up_int(d("0.49")), d("0"));
    assert_eq!(round_half_up_int(d("-9.5")), d("-10"));

    assert_eq!(round_half_up_2dp(d("10.005")), d("10.01"));
    assert_eq!(round_half_up_2dp(d("10.015")), d("10.02"));
    assert_eq!(round_half_up_2dp(d("10.004")), d("10.00"));
    assert_eq!(round_half_up_2dp(d("-10.005")), d("-10.01"));
    assert_eq!(
        round_half_up_2dp(Decimal::ONE / Decimal::from(3)),
        d("0.33")
    );
    assert_eq!(
        round_half_up_2dp(Decimal::from(2) / Decimal::from(3)),
        d("0.67")
    );
    assert_eq!(
        round_half_up_2dp(Decimal::from(29) / Decimal::from(3)),
        d("9.67")
    );
    assert_eq!(round_half_up_2dp(d("9.5")).to_string(), "9.50");
    assert_eq!(round_half_up_2dp(d("9")).to_string(), "9.00");
}

#[test]
fn twelve_whole_course_ignores_empty_rounds_half_up_and_clamps() {
    let student = id(1);
    let other_student = id(2);
    let m1 = 100;

    let inputs = PeriodSuggestionInputs {
        settings: Settings::default(),
        groups: vec![],
        assignments: vec![
            assignment(10, m1, None, "12", false),
            assignment(11, m1, None, "12", false),
            assignment(12, m1, None, "12", false),
        ],
        published_scores: HashMap::from([
            ((student, id(10)), d("9")),
            ((student, id(12)), d("10")),
            ((other_student, id(11)), d("2")),
        ]),
        unpublished_draft_assignments: HashMap::from([
            (student, vec![id(11)]),
            (other_student, vec![id(10), id(11)]),
        ]),
    };

    let s = compute_period_suggestion(
        GradingScale::Twelve,
        &whole_course(),
        student,
        &inputs,
        &[],
        0,
    );
    assert_eq!(s.raw_suggested, Some(d("9.50")));
    assert_eq!(s.raw_suggested.unwrap().to_string(), "9.50");
    assert_eq!(s.suggested_score, Some(d("10")));
    assert_eq!(s.passed, None);
    assert_eq!(s.unpublished_drafts, 1);
    assert_eq!(s.missing_sources, 0);

    // Average [1, 1] -> 1.
    let ones = PeriodSuggestionInputs {
        published_scores: HashMap::from([((student, id(10)), d("1")), ((student, id(11)), d("1"))]),
        ..inputs.clone()
    };
    let s1 = compute_period_suggestion(
        GradingScale::Twelve,
        &whole_course(),
        student,
        &ones,
        &[],
        0,
    );
    assert_eq!(s1.raw_suggested, Some(d("1.00")));
    assert_eq!(s1.suggested_score, Some(d("1")));

    // Average [0.4] -> raw 0.40, clamped up to 1 on 1..=12.
    let clamped_low = PeriodSuggestionInputs {
        published_scores: HashMap::from([((student, id(10)), d("0.4"))]),
        ..inputs.clone()
    };
    let s_low = compute_period_suggestion(
        GradingScale::Twelve,
        &whole_course(),
        student,
        &clamped_low,
        &[],
        0,
    );
    assert_eq!(s_low.raw_suggested, Some(d("0.40")));
    assert_eq!(s_low.suggested_score, Some(d("1")));

    // Unlikely over-12 score clamps down to 12.
    let clamped_high = PeriodSuggestionInputs {
        published_scores: HashMap::from([((student, id(10)), d("13"))]),
        ..inputs.clone()
    };
    let s_high = compute_period_suggestion(
        GradingScale::Twelve,
        &whole_course(),
        student,
        &clamped_high,
        &[],
        0,
    );
    assert_eq!(s_high.suggested_score, Some(d("12")));

    // No graded marks -> None.
    let empty = PeriodSuggestionInputs {
        published_scores: HashMap::new(),
        ..inputs
    };
    let s_none = compute_period_suggestion(
        GradingScale::Twelve,
        &whole_course(),
        student,
        &empty,
        &[],
        0,
    );
    assert_eq!(s_none.raw_suggested, None);
    assert_eq!(s_none.suggested_score, None);
    assert_eq!(s_none.unpublished_drafts, 1);
}

#[test]
fn twelve_modules_counts_only_mapped_modules_and_handles_empty() {
    let student = id(1);
    let m1 = 100;
    let m2 = 200;

    let inputs = PeriodSuggestionInputs {
        settings: Settings::default(),
        groups: vec![],
        assignments: vec![
            assignment(10, m1, None, "12", false),
            assignment(11, m1, None, "12", false),
            assignment(12, m2, None, "12", false),
        ],
        published_scores: HashMap::from([
            ((student, id(10)), d("10")),
            ((student, id(11)), d("10")),
            ((student, id(12)), d("2")),
        ]),
        unpublished_draft_assignments: HashMap::from([(student, vec![id(10), id(12)])]),
    };

    // Period scoped to m1 ignores m2 score (2) and m2 draft (id 12).
    let s_m1 = compute_period_suggestion(
        GradingScale::Twelve,
        &modules_period(&[m1]),
        student,
        &inputs,
        &[],
        0,
    );
    assert_eq!(s_m1.raw_suggested, Some(d("10.00")));
    assert_eq!(s_m1.suggested_score, Some(d("10")));
    assert_eq!(s_m1.unpublished_drafts, 1);

    // 0 mapped modules -> None and 0 drafts.
    let s_empty = compute_period_suggestion(
        GradingScale::Twelve,
        &modules_period(&[]),
        student,
        &inputs,
        &[],
        0,
    );
    assert_eq!(s_empty.raw_suggested, None);
    assert_eq!(s_empty.suggested_score, None);
    assert_eq!(s_empty.unpublished_drafts, 0);

    // Mapped module with 0 graded marks -> None.
    let m3 = 300;
    let s_ungraded = compute_period_suggestion(
        GradingScale::Twelve,
        &modules_period(&[m3]),
        student,
        &inputs,
        &[],
        0,
    );
    assert_eq!(s_ungraded.raw_suggested, None);
    assert_eq!(s_ungraded.suggested_score, None);
}

#[test]
fn hundred_whole_course_honors_layout_rules_rounds_half_up_and_caps_by_target() {
    let student = id(1);
    let m1 = id(100);
    let g_capped = id(500);
    let g_best_k = id(501);
    let g_practice = id(502);
    let g_bonus = id(503);

    let inputs = PeriodSuggestionInputs {
        settings: Settings {
            target: d("100"),
            pass_mark: Some(d("60")),
            layout: Layout::Custom,
        },
        groups: vec![
            GroupDef {
                cap: Some(d("30")),
                ..GroupDef::plain(g_capped, "Labs")
            },
            GroupDef {
                best_k: Some(2),
                ..GroupDef::plain(g_best_k, "Quizzes")
            },
            GroupDef {
                counts: false,
                ..GroupDef::plain(g_practice, "Practice")
            },
            GroupDef {
                bonus: true,
                ..GroupDef::plain(g_bonus, "Bonus")
            },
        ],
        assignments: vec![
            // Capped group: 20 + 20 = 40 -> capped at 30.
            assignment(1, 100, Some(g_capped), "20", false),
            assignment(2, 100, Some(g_capped), "20", false),
            // Best-K=2: 15, 5, 20 -> 15 + 20 = 35.
            assignment(3, 100, Some(g_best_k), "20", false),
            assignment(4, 100, Some(g_best_k), "20", false),
            assignment(5, 100, Some(g_best_k), "20", false),
            // Practice: 10 ignored.
            assignment(6, 100, Some(g_practice), "10", false),
            // Loose exam: 14.50.
            assignment(7, 100, None, "30", false),
            // Bonus: 5.00 -> total 30 + 35 + 14.50 + 5.00 = 84.50.
            assignment(8, 100, Some(g_bonus), "5", true),
        ],
        published_scores: HashMap::from([
            ((student, id(1)), d("20")),
            ((student, id(2)), d("20")),
            ((student, id(3)), d("15")),
            ((student, id(4)), d("5")),
            ((student, id(5)), d("20")),
            ((student, id(6)), d("10")),
            ((student, id(7)), d("14.50")),
            ((student, id(8)), d("5.00")),
        ]),
        unpublished_draft_assignments: HashMap::from([(student, vec![id(7)])]),
    };
    let _ = m1;

    let s = compute_period_suggestion(
        GradingScale::Hundred,
        &whole_course(),
        student,
        &inputs,
        &[],
        0,
    );
    assert_eq!(s.raw_suggested, Some(d("84.50")));
    assert_eq!(s.suggested_score, Some(d("85")));
    assert_eq!(s.passed, Some(true));
    assert_eq!(s.unpublished_drafts, 1);

    // Exceeding target: loose exam 40 -> raw before target 110, capped at target 100.00.
    let mut capped = inputs.clone();
    capped.published_scores.insert((student, id(7)), d("40"));
    let s_cap = compute_period_suggestion(
        GradingScale::Hundred,
        &whole_course(),
        student,
        &capped,
        &[],
        0,
    );
    assert_eq!(s_cap.raw_suggested, Some(d("100.00")));
    assert_eq!(s_cap.suggested_score, Some(d("100")));
    assert_eq!(s_cap.suggested_score.unwrap().to_string(), "100");
    assert_eq!(s_cap.passed, Some(true));

    // Postgres numeric(6,2) target like "100.00" still yields integer-scaled suggested_score.
    let mut pg_target = capped.clone();
    pg_target.settings.target = d("100.00");
    let s_pg_cap = compute_period_suggestion(
        GradingScale::Hundred,
        &whole_course(),
        student,
        &pg_target,
        &[],
        0,
    );
    assert_eq!(s_pg_cap.suggested_score.unwrap().to_string(), "100");

    // Below pass mark: raw 59.50 -> rounded 60, passed evaluates raw >= 60 -> false.
    let below_pass = PeriodSuggestionInputs {
        settings: Settings {
            target: d("100"),
            pass_mark: Some(d("60")),
            layout: Layout::Course,
        },
        groups: vec![GroupDef::plain(id(100), "M1")],
        assignments: vec![assignment(1, 100, Some(id(100)), "100", false)],
        published_scores: HashMap::from([((student, id(1)), d("59.50"))]),
        unpublished_draft_assignments: HashMap::new(),
    };
    let s_fail = compute_period_suggestion(
        GradingScale::Hundred,
        &whole_course(),
        student,
        &below_pass,
        &[],
        0,
    );
    assert_eq!(s_fail.raw_suggested, Some(d("59.50")));
    assert_eq!(s_fail.suggested_score, Some(d("60")));
    assert_eq!(s_fail.passed, Some(false));
}

#[test]
fn hundred_modules_scopes_entries_groups_and_drafts_in_course_and_custom_layouts() {
    let student = id(1);
    let m1 = 100;
    let m2 = 200;
    let g_custom = id(500);

    // Course layout: module 1 capped at 50, module 2 plain.
    let course_inputs = PeriodSuggestionInputs {
        settings: Settings {
            target: d("100"),
            pass_mark: Some(d("40")),
            layout: Layout::Course,
        },
        groups: vec![
            GroupDef {
                cap: Some(d("50")),
                ..GroupDef::plain(id(m1), "Module 1")
            },
            GroupDef::plain(id(m2), "Module 2"),
        ],
        assignments: vec![
            assignment(1, m1, Some(id(m1)), "40", false),
            assignment(2, m1, Some(id(m1)), "40", false),
            assignment(3, m2, Some(id(m2)), "50", false),
        ],
        published_scores: HashMap::from([
            ((student, id(1)), d("30")),
            ((student, id(2)), d("30")),
            ((student, id(3)), d("45")),
        ]),
        unpublished_draft_assignments: HashMap::from([(student, vec![id(1), id(3)])]),
    };

    let s_m1 = compute_period_suggestion(
        GradingScale::Hundred,
        &modules_period(&[m1]),
        student,
        &course_inputs,
        &[],
        0,
    );
    assert_eq!(s_m1.raw_suggested, Some(d("50.00")));
    assert_eq!(s_m1.suggested_score, Some(d("50")));
    assert_eq!(s_m1.passed, Some(true));
    assert_eq!(s_m1.unpublished_drafts, 1);

    // Custom layout: custom group spans m1 and m2; scoping to m1 counts only m1 assignments.
    let custom_inputs = PeriodSuggestionInputs {
        settings: Settings {
            target: d("100"),
            pass_mark: None,
            layout: Layout::Custom,
        },
        groups: vec![GroupDef {
            best_k: Some(1),
            ..GroupDef::plain(g_custom, "Best 1")
        }],
        assignments: vec![
            assignment(1, m1, Some(g_custom), "30", false),
            assignment(2, m1, Some(g_custom), "30", false),
            assignment(3, m2, Some(g_custom), "50", false),
        ],
        published_scores: HashMap::from([
            ((student, id(1)), d("25.50")),
            ((student, id(2)), d("10")),
            ((student, id(3)), d("49")),
        ]),
        unpublished_draft_assignments: HashMap::new(),
    };
    let s_custom = compute_period_suggestion(
        GradingScale::Hundred,
        &modules_period(&[m1]),
        student,
        &custom_inputs,
        &[],
        0,
    );
    assert_eq!(s_custom.raw_suggested, Some(d("25.50")));
    assert_eq!(s_custom.suggested_score, Some(d("26")));
    assert_eq!(s_custom.passed, None);

    // Empty mapped modules -> None.
    let s_empty = compute_period_suggestion(
        GradingScale::Hundred,
        &modules_period(&[]),
        student,
        &course_inputs,
        &[],
        0,
    );
    assert_eq!(s_empty.raw_suggested, None);
    assert_eq!(s_empty.suggested_score, None);
    assert_eq!(s_empty.passed, None);
    assert_eq!(s_empty.unpublished_drafts, 0);
}

#[test]
fn periods_rollup_handles_scores_exempt_missing_and_non_numeric_statuses() {
    let student = id(1);
    let empty_inputs = PeriodSuggestionInputs {
        settings: Settings {
            target: d("100"),
            pass_mark: Some(d("60")),
            layout: Layout::Course,
        },
        groups: vec![],
        assignments: vec![],
        published_scores: HashMap::new(),
        unpublished_draft_assignments: HashMap::new(),
    };
    let rollup = rollup_period(&[10, 20]);

    // [9, 10] -> raw = 9.50, suggested = 10.
    let both_scored = compute_period_suggestion(
        GradingScale::Twelve,
        &rollup,
        student,
        &empty_inputs,
        &[
            ChildPeriodGrade {
                period_id: id(10),
                score: Some(d("9")),
                status: None,
            },
            ChildPeriodGrade {
                period_id: id(20),
                score: Some(d("10")),
                status: None,
            },
            // Unrelated child period ignored.
            ChildPeriodGrade {
                period_id: id(99),
                score: None,
                status: Some(FinalStatus::NotAttested),
            },
        ],
        1,
    );
    assert_eq!(both_scored.raw_suggested, Some(d("9.50")));
    assert_eq!(both_scored.suggested_score, Some(d("10")));
    assert_eq!(both_scored.passed, None);
    assert_eq!(both_scored.unpublished_drafts, 1);
    assert_eq!(both_scored.missing_sources, 0);

    // [9, Exempt] -> raw = 9.00, suggested = 9.
    let one_exempt = compute_period_suggestion(
        GradingScale::Twelve,
        &rollup,
        student,
        &empty_inputs,
        &[
            ChildPeriodGrade {
                period_id: id(10),
                score: Some(d("9")),
                status: None,
            },
            ChildPeriodGrade {
                period_id: id(20),
                score: None,
                status: Some(FinalStatus::Exempt),
            },
        ],
        0,
    );
    assert_eq!(one_exempt.raw_suggested, Some(d("9.00")));
    assert_eq!(one_exempt.suggested_score, Some(d("9")));
    assert_eq!(one_exempt.missing_sources, 0);

    // [9, NotAttested], [9, Passed], [9, Failed], and [9, None] -> suggested = None, missing_sources = 1.
    for missing_child in [
        Some(ChildPeriodGrade {
            period_id: id(20),
            score: None,
            status: Some(FinalStatus::NotAttested),
        }),
        Some(ChildPeriodGrade {
            period_id: id(20),
            score: None,
            status: Some(FinalStatus::Passed),
        }),
        Some(ChildPeriodGrade {
            period_id: id(20),
            score: None,
            status: Some(FinalStatus::Failed),
        }),
        Some(ChildPeriodGrade {
            period_id: id(20),
            score: None,
            status: None,
        }),
        None,
    ] {
        let mut children = vec![ChildPeriodGrade {
            period_id: id(10),
            score: Some(d("9")),
            status: None,
        }];
        if let Some(c) = missing_child {
            children.push(c);
        }
        let res = compute_period_suggestion(
            GradingScale::Twelve,
            &rollup,
            student,
            &empty_inputs,
            &children,
            0,
        );
        assert_eq!(res.suggested_score, None, "{missing_child:?}");
        assert_eq!(res.raw_suggested, None, "{missing_child:?}");
        assert_eq!(res.missing_sources, 1, "{missing_child:?}");
    }

    // [Exempt, Exempt] -> suggested = None, missing_sources = 0.
    let all_exempt = compute_period_suggestion(
        GradingScale::Twelve,
        &rollup,
        student,
        &empty_inputs,
        &[
            ChildPeriodGrade {
                period_id: id(10),
                score: None,
                status: Some(FinalStatus::Exempt),
            },
            ChildPeriodGrade {
                period_id: id(20),
                score: None,
                status: Some(FinalStatus::Exempt),
            },
        ],
        0,
    );
    assert_eq!(all_exempt.suggested_score, None);
    assert_eq!(all_exempt.raw_suggested, None);
    assert_eq!(all_exempt.missing_sources, 0);

    // Hundred rollup respects target and pass_mark.
    let hundred_rollup = compute_period_suggestion(
        GradingScale::Hundred,
        &rollup,
        student,
        &empty_inputs,
        &[
            ChildPeriodGrade {
                period_id: id(10),
                score: Some(d("80")),
                status: None,
            },
            ChildPeriodGrade {
                period_id: id(20),
                score: Some(d("89")),
                status: None,
            },
        ],
        0,
    );
    assert_eq!(hundred_rollup.raw_suggested, Some(d("84.50")));
    assert_eq!(hundred_rollup.suggested_score, Some(d("85")));
    assert_eq!(hundred_rollup.passed, Some(true));
}
