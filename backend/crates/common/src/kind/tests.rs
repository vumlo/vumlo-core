use super::*;

#[test]
fn kind_text_round_trips() {
    for kind in [Kind::Student, Kind::Staff] {
        assert_eq!(kind.as_str().parse::<Kind>(), Ok(kind));
    }
    assert!("admin".parse::<Kind>().is_err());
}
