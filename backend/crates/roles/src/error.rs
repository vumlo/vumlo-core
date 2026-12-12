#[derive(Debug, thiserror::Error)]
pub enum RolesError {
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}
