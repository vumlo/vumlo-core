use serde_json::json;
use uuid::Uuid;

use super::*;

fn profiles() -> EffectiveProfiles {
    EffectiveProfiles::unrestricted()
}

fn doc(words: &str) -> Value {
    json!({
        "v": 1,
        "blocks": [{"id": "p", "type": "paragraph", "content": [{"type": "text", "text": words}]}],
        "attachments": []
    })
}

fn paths(errors: &DocumentErrors) -> Vec<String> {
    errors.iter().map(|error| error.path.clone()).collect()
}

#[test]
fn the_body_is_an_object_with_only_a_url_and_a_description() {
    let stored = validate_body(
        &json!({"url": "  https://example.org/notes?a=1#top ", "description": doc("notes")}),
        &profiles(),
    )
    .unwrap();
    assert_eq!(stored["url"], json!("https://example.org/notes?a=1#top"));
    assert_eq!(stored["description"]["blocks"][0]["id"], "p");
    assert_eq!(validate_body(&json!({}), &profiles()), Ok(Map::new()));

    let not_an_object = validate_body(&json!([1]), &profiles()).unwrap_err();
    assert_eq!(paths(&not_an_object), [""]);
    let unknown = validate_body(&json!({"title": "x"}), &profiles()).unwrap_err();
    assert_eq!(paths(&unknown), ["title"]);

    for bad in [
        json!(""),
        json!("   "),
        json!(123),
        json!("/relative/path"),
        json!("ftp://example.org/file"),
        json!("javascript:alert(1)"),
        json!("data:text/html,<script>"),
        json!("https://"),
        json!("https:///path"),
        json!("https://?q=1"),
        json!("https://example.org/a b"),
        json!(format!("https://example.org/{}", "a".repeat(2040))),
    ] {
        let err = validate_body(&json!({"url": bad}), &profiles()).unwrap_err();
        assert_eq!(paths(&err), ["url"], "bad url: {bad}");
    }

    let bad_description =
        validate_body(&json!({"description": {"v": 2}}), &profiles()).unwrap_err();
    assert!(
        paths(&bad_description)
            .iter()
            .all(|path| path.starts_with("description")),
        "{:?}",
        paths(&bad_description)
    );
}

#[test]
fn the_files_of_a_link_come_only_from_its_description() {
    let id = Uuid::now_v7();
    let body = json!({
        "url": "https://example.org",
        "description": {
            "v": 1,
            "blocks": [{"id": "f", "type": "file", "props": {"file_id": id.to_string()}}],
            "attachments": []
        }
    });
    let refs = Link.body_file_refs(body.as_object().unwrap()).unwrap();
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].id, id);
    assert_eq!(refs[0].path, "body.description.blocks[0].props.file_id");

    let no_desc = json!({"url": "https://example.org"});
    assert_eq!(
        Link.body_file_refs(no_desc.as_object().unwrap()),
        Ok(Vec::new())
    );
}

#[test]
fn a_link_needs_a_valid_url_before_it_is_published() {
    let with = json!({"url": "https://example.org/notes"});
    assert_eq!(Link.check_publishable(with.as_object().unwrap()), Ok(()));

    for without in [
        json!({}),
        json!({"description": doc("x")}),
        json!({"url": ""}),
        json!({"url": "javascript:alert(1)"}),
    ] {
        assert!(
            Link.check_publishable(without.as_object().unwrap())
                .is_err(),
            "{without}"
        );
    }

    assert_eq!(Link.default_body(), Map::new());
    assert_eq!(Link.id(), "link");
    assert!(Link.graded().is_none());
    assert_eq!(Link.default_completion(), CompletionPolicy::Marked);
}
