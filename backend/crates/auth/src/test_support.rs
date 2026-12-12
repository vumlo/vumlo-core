use access::test_support::Role;
use sqlx::PgConnection;
use uuid::Uuid;

use super::service::create_user;
use super::{AuthError, HashedPassword, NewUser, User};

/// Seeds a user for the unit tests of any crate above, with no audit row. Not compiled into the
/// server: production code creates users only through the audited functions (ADR-0034).
pub async fn create_user_unaudited_for_tests(
    conn: &mut PgConnection,
    new: NewUser,
    password: HashedPassword,
) -> Result<User, AuthError> {
    create_user(conn, new, password).await
}

/// The institution roles a person of this test role holds: the built-in ones of the catalog, by id.
/// The kind is `role.kind()`.
pub fn roles_for_tests(role: Role) -> Vec<Uuid> {
    match role {
        Role::Admin => vec![roles::ids::FULL_ADMIN],
        Role::Teacher => vec![roles::ids::INSTITUTION_TEACHER],
        Role::Student => Vec::new(),
    }
}
