use std::borrow::Cow;
use std::error::Error as StdError;
use std::fmt;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use sqlx::error::DatabaseError;

use super::ApiError;

#[derive(Debug)]
struct FakeDbError {
    code: &'static str,
}

impl fmt::Display for FakeDbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "db error {}", self.code)
    }
}

impl StdError for FakeDbError {}

impl DatabaseError for FakeDbError {
    fn message(&self) -> &str {
        "fake db error"
    }

    fn code(&self) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed(self.code))
    }

    fn as_error(&self) -> &(dyn StdError + Send + Sync + 'static) {
        self
    }

    fn as_error_mut(&mut self) -> &mut (dyn StdError + Send + Sync + 'static) {
        self
    }

    fn into_error(self: Box<Self>) -> Box<dyn StdError + Send + Sync + 'static> {
        self
    }

    fn kind(&self) -> sqlx::error::ErrorKind {
        sqlx::error::ErrorKind::Other
    }
}

fn db_err(code: &'static str) -> sqlx::Error {
    sqlx::Error::Database(Box::new(FakeDbError { code }))
}

#[test]
fn serialization_and_deadlock_map_to_conflict() {
    for code in ["40P01", "40001"] {
        let resp = ApiError::from_db("test", &db_err(code)).into_response();
        assert_eq!(resp.status(), StatusCode::CONFLICT, "code {code}");
    }
}

#[test]
fn transient_unavailable_codes_map_to_service_unavailable() {
    for code in ["08006", "53300", "57P01"] {
        let resp = ApiError::from_db("test", &db_err(code)).into_response();
        assert_eq!(
            resp.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "code {code}"
        );
    }
}

#[test]
fn other_db_codes_map_to_internal_server_error() {
    let resp = ApiError::from_db("test", &db_err("23505")).into_response();
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
}
