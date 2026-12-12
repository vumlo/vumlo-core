use sqlx::PgPool;

/// What the routes of the catalog need from the application.
#[derive(Clone)]
pub struct RolesState {
    pub db: PgPool,
}
