//! The `link` type (ADR-0024, ADR-0098): an external URL (`http://` or `https://`) with an
//! optional rich-text description, shared with the course. It has no points and nothing is handed
//! in; a student marks it done.

use api_types::ProfileName;
use serde_json::{Map, Value};

use crate::{
    ActivityType, CompletionPolicy, ConfigError, DocumentError, DocumentErrors, EffectiveProfiles,
    FileRef, Graded, file_refs_under, valid_href, validate_document,
};

pub const ID: &str = "link";

/// The keys the body of a link item may have.
const BODY_KEYS: [&str; 2] = ["url", "description"];

fn problem(path: &str, message: &'static str) -> DocumentErrors {
    DocumentErrors::one(path, message)
}

/// Checks `http://` or `https://`, length <= `MAX_HREF_CHARS`, no whitespace/control chars, and a
/// non-empty host authority.
pub fn valid_url(raw: &str) -> bool {
    if !valid_href(raw) {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or("");
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    !host.is_empty() && !host.starts_with(':')
}

fn url_of(body: &Map<String, Value>) -> Option<&str> {
    body.get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Validates the body of a link item: an object with at most `url` (`http://` or `https://`, at
/// most 2048 characters) and `description` (a document of the profile `full`). Returns the body to
/// store, with `url` trimmed and `description` as a canonical document.
pub fn validate_body(
    body: &Value,
    profiles: &EffectiveProfiles,
) -> Result<Map<String, Value>, DocumentErrors> {
    let Value::Object(given) = body else {
        return Err(problem("", "the body of a link item must be an object"));
    };
    if let Some(unknown) = given.keys().find(|key| !BODY_KEYS.contains(&key.as_str())) {
        return Err(problem(unknown, "only `url` and `description` are allowed"));
    }
    let mut stored = Map::new();
    if let Some(url) = given.get("url") {
        let trimmed = url.as_str().map(str::trim);
        let Some(clean) = trimmed.filter(|value| valid_url(value)) else {
            return Err(problem(
                "url",
                "must be an http:// or https:// URL of at most 2048 characters",
            ));
        };
        stored.insert("url".to_owned(), Value::String(clean.to_owned()));
    }
    if let Some(description) = given.get("description") {
        let valid =
            validate_document(description, ProfileName::Full, profiles).map_err(|errors| {
                DocumentErrors::of(
                    errors
                        .iter()
                        .map(|error| DocumentError {
                            path: if error.path.is_empty() {
                                "description".to_owned()
                            } else {
                                format!("description.{}", error.path)
                            },
                            message: error.message,
                        })
                        .collect(),
                )
            })?;
        stored.insert(
            "description".to_owned(),
            Value::Object(valid.as_body().clone()),
        );
    }
    Ok(stored)
}

pub struct Link;

impl ActivityType for Link {
    fn id(&self) -> &'static str {
        ID
    }

    fn default_completion(&self) -> CompletionPolicy {
        CompletionPolicy::Marked
    }

    fn graded(&self) -> Option<&dyn Graded> {
        None
    }

    fn default_body(&self) -> Map<String, Value> {
        Map::new()
    }

    fn validate_body(
        &self,
        body: &Value,
        profiles: &EffectiveProfiles,
    ) -> Result<Map<String, Value>, DocumentErrors> {
        validate_body(body, profiles)
    }

    fn body_file_refs(&self, body: &Map<String, Value>) -> Result<Vec<FileRef>, DocumentErrors> {
        let Some(description) = body.get("description") else {
            return Ok(Vec::new());
        };
        file_refs_under("body.description", description)
    }

    fn check_publishable(&self, body: &Map<String, Value>) -> Result<(), ConfigError> {
        if url_of(body).is_some_and(valid_url) {
            Ok(())
        } else {
            Err(ConfigError::new(
                "a link item needs a URL before it is published",
            ))
        }
    }
}

#[cfg(test)]
mod tests;
