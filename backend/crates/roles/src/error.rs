use common::ApiError;

#[derive(Debug, thiserror::Error)]
pub enum RolesError {
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

impl From<RolesError> for ApiError {
    fn from(error: RolesError) -> Self {
        match error {
            RolesError::Db(e) => Self::from_db("roles", &e),
        }
    }
}
