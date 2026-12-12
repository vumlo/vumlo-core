//! SQL only. Every function takes the connection it runs on and never begins a transaction.

use access::{Ability, AbilitySet, Audience};
use chrono::{DateTime, Utc};
use common::{Kind, Role};
use sqlx::PgConnection;
use uuid::Uuid;

use super::model::{
    NewUser, RoleCounts, SessionInfo, SessionKind, TokenPurpose, User, UserFilter, UserStatus,
};

pub struct LoginRecord {
    pub user: User,
    pub password_hash: String,
    pub email_verified: bool,
}

/// One row of `auth.accounts`: a person with the abilities their institution roles give them, as
/// the names the catalog stores.
struct PersonRow {
    id: Uuid,
    email: String,
    name: String,
    surname: String,
    kind: Kind,
    abilities: Vec<String>,
    status: UserStatus,
    must_change_password: bool,
    created_at: DateTime<Utc>,
}

impl From<PersonRow> for User {
    fn from(row: PersonRow) -> Self {
        Self {
            id: row.id,
            email: row.email,
            name: row.name,
            surname: row.surname,
            kind: row.kind,
            abilities: AbilitySet::from_names(&row.abilities),
            status: row.status,
            must_change_password: row.must_change_password,
            created_at: row.created_at,
        }
    }
}

/// What registration, the reset request and the mail handler need to know about an account.
pub struct AccountRow {
    pub id: Uuid,
    pub email: String,
    pub name: String,
    pub surname: String,
    pub kind: Kind,
    pub abilities: Vec<String>,
    pub status: UserStatus,
    pub email_verified: bool,
}

impl AccountRow {
    /// The institution role the API shows for this account (ADR-0101, until PR 3).
    pub fn role(&self) -> Role {
        access::role_of(self.kind, AbilitySet::from_names(&self.abilities))
    }
}

pub struct SessionLookup {
    pub session_id: Uuid,
    pub kind: SessionKind,
    pub audience: Audience,
    /// Seconds since `last_seen_at`; the service decides whether the session is due a refresh.
    pub idle_secs: f64,
    pub user_id: Uuid,
    /// What the person is, and what their institution roles give them, as of this request.
    pub person_kind: Kind,
    pub abilities: AbilitySet,
    pub must_change_password: bool,
}

/// The user with a password identity for `email` (already normalized), if any.
pub async fn find_login(
    conn: &mut PgConnection,
    email: &str,
) -> Result<Option<LoginRecord>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT u.id AS "id!", u.email AS "email!", u.name AS "name!", u.surname AS "surname!",
                  u.kind AS "kind!: Kind", u.abilities AS "abilities!",
                  u.status AS "status!: UserStatus",
                  u.must_change_password AS "must_change_password!",
                  u.created_at AS "created_at!",
                  i.password_hash AS "password_hash!",
                  u.email_verified_at IS NOT NULL AS "email_verified!"
           FROM auth.accounts u
           JOIN auth.identities i ON i.user_id = u.id AND i.provider = 'password'
           WHERE u.email = $1"#,
        email
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|r| LoginRecord {
        user: User::from(PersonRow {
            id: r.id,
            email: r.email,
            name: r.name,
            surname: r.surname,
            kind: r.kind,
            abilities: r.abilities,
            status: r.status,
            must_change_password: r.must_change_password,
            created_at: r.created_at,
        }),
        password_hash: r.password_hash,
        email_verified: r.email_verified,
    }))
}

/// Locks the password identity and the user `FOR SHARE` until the transaction ends and says
/// whether the account is still active and the password hash is still `password_hash`. A change of
/// either waits for this transaction (ADR-0038).
///
/// The identity is locked first, then the user: the order a password reset writes them in. One statement
/// over both (`FOR SHARE OF u, i`) took them in the planner's order, and a login that held the user while it
/// waited for the identity deadlocked with a reset that held the identity and wanted the user.
pub async fn lock_verified_login(
    conn: &mut PgConnection,
    user_id: Uuid,
    password_hash: &str,
) -> Result<bool, sqlx::Error> {
    let identity = sqlx::query_scalar!(
        r#"SELECT 1 AS "locked!"
           FROM auth.identities
           WHERE user_id = $1 AND provider = 'password' AND password_hash = $2
           FOR SHARE"#,
        user_id,
        password_hash
    )
    .fetch_optional(&mut *conn)
    .await?;
    if identity.is_none() {
        return Ok(false);
    }
    let user = sqlx::query_scalar!(
        r#"SELECT 1 AS "locked!" FROM auth.users WHERE id = $1 AND status = 'active' FOR SHARE"#,
        user_id
    )
    .fetch_optional(conn)
    .await?;
    Ok(user.is_some())
}

pub async fn insert_user(
    conn: &mut PgConnection,
    id: Uuid,
    new: &NewUser,
    must_change_password: bool,
) -> Result<User, sqlx::Error> {
    let (kind, role_id) = roles::ids::of_role(new.role);
    sqlx::query!(
        "INSERT INTO auth.users
             (id, email, name, surname, kind, must_change_password, email_verified_at)
         VALUES ($1, $2, $3, $4, $5, $6, now())",
        id,
        new.email.as_str(),
        new.name.as_str(),
        new.surname.as_str(),
        kind.as_str(),
        must_change_password
    )
    .execute(&mut *conn)
    .await?;
    set_institution_roles(conn, id, role_id.as_slice()).await?;
    find_user(conn, id).await?.ok_or(sqlx::Error::RowNotFound)
}

/// Makes `role_ids` the institution roles of the person, and no others.
pub async fn set_institution_roles(
    conn: &mut PgConnection,
    user_id: Uuid,
    role_ids: &[Uuid],
) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM auth.user_roles WHERE user_id = $1", user_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query!(
        "INSERT INTO auth.user_roles (user_id, role_id) SELECT $1, unnest($2::uuid[])",
        user_id,
        role_ids
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn insert_password_identity(
    conn: &mut PgConnection,
    user_id: Uuid,
    password_hash: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO auth.identities (id, user_id, provider, subject, password_hash)
         VALUES ($1, $2, 'password', $3, $4)",
        Uuid::now_v7(),
        user_id,
        user_id.to_string(),
        password_hash
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Stores a session and returns its expiry, computed with the database clock.
pub async fn insert_session(
    conn: &mut PgConnection,
    user_id: Uuid,
    token_hash: &[u8],
    kind: SessionKind,
    audience: Audience,
    lifetime_secs: i64,
) -> Result<DateTime<Utc>, sqlx::Error> {
    let expires_at = sqlx::query_scalar!(
        "INSERT INTO auth.sessions (id, user_id, token_hash, kind, audience, expires_at)
         VALUES ($1, $2, $3, $4, $5, now() + $6::bigint * interval '1 second')
         RETURNING expires_at",
        Uuid::now_v7(),
        user_id,
        token_hash,
        kind.as_str(),
        audience.as_str(),
        lifetime_secs
    )
    .fetch_one(&mut *conn)
    .await?;
    // Every new session is a sign-in (ADR-0053); a refreshed one is not.
    sqlx::query!(
        "INSERT INTO auth.last_logins (user_id, at) VALUES ($1, now())
         ON CONFLICT (user_id) DO UPDATE SET at = EXCLUDED.at",
        user_id
    )
    .execute(conn)
    .await?;
    Ok(expires_at)
}

/// People by institution role (all statuses), and how many are disabled (ADR-0053).
pub async fn role_counts(conn: &mut PgConnection) -> Result<RoleCounts, sqlx::Error> {
    sqlx::query_as!(
        RoleCounts,
        r#"SELECT count(*) AS "all!",
                  count(*) FILTER (WHERE kind = 'student') AS "student!",
                  count(*) FILTER (WHERE kind = 'staff' AND NOT $1 = ANY(abilities)) AS "teacher!",
                  count(*) FILTER (WHERE $1 = ANY(abilities)) AS "admin!",
                  count(*) FILTER (WHERE status = 'disabled') AS "disabled!"
           FROM auth.accounts"#,
        Ability::RolesDefine.as_str()
    )
    .fetch_one(conn)
    .await
}

/// When the person last signed in; `None` if never since the time was recorded.
pub async fn last_login_at(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT at FROM auth.last_logins WHERE user_id = $1",
        user_id
    )
    .fetch_optional(conn)
    .await
}

/// The live session for a token hash, if its user is active and it has not expired.
pub async fn find_session(
    conn: &mut PgConnection,
    token_hash: &[u8],
) -> Result<Option<SessionLookup>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT s.id AS session_id, s.kind AS "kind: SessionKind",
                  s.audience AS "audience: Audience",
                  extract(epoch FROM now() - s.last_seen_at)::float8 AS "idle_secs!",
                  u.id AS "user_id!", u.kind AS "person_kind!: Kind", u.abilities AS "abilities!",
                  u.must_change_password AS "must_change_password!"
           FROM auth.sessions s
           JOIN auth.accounts u ON u.id = s.user_id
           WHERE s.token_hash = $1 AND s.expires_at > now() AND u.status = 'active'
             AND (s.audience = 'app' OR $2 = ANY(u.abilities))"#,
        token_hash,
        Ability::RolesDefine.as_str()
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|r| SessionLookup {
        session_id: r.session_id,
        kind: r.kind,
        audience: r.audience,
        idle_secs: r.idle_secs,
        user_id: r.user_id,
        person_kind: r.person_kind,
        abilities: AbilitySet::from_names(&r.abilities),
        must_change_password: r.must_change_password,
    }))
}

/// Marks the session as seen and, for sliding kinds, pushes the expiry forward, but never past
/// `cap_secs` after its creation. Does nothing when it was refreshed within `gap_secs`, so
/// concurrent requests write at most once.
pub async fn touch_session(
    conn: &mut PgConnection,
    session_id: Uuid,
    slide_secs: Option<i64>,
    cap_secs: Option<i64>,
    gap_secs: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE auth.sessions
         SET last_seen_at = now(),
             expires_at = CASE
                 WHEN $2::bigint IS NULL THEN expires_at
                 WHEN $3::bigint IS NULL THEN now() + $2::bigint * interval '1 second'
                 ELSE LEAST(now() + $2::bigint * interval '1 second',
                            created_at + $3::bigint * interval '1 second') END
         WHERE id = $1 AND last_seen_at < now() - $4::bigint * interval '1 second'",
        session_id,
        slide_secs,
        cap_secs,
        gap_secs
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn delete_session(
    conn: &mut PgConnection,
    session_id: Uuid,
    user_id: Uuid,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "DELETE FROM auth.sessions WHERE id = $1 AND user_id = $2",
        session_id,
        user_id
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

pub async fn find_user(conn: &mut PgConnection, id: Uuid) -> Result<Option<User>, sqlx::Error> {
    let row = sqlx::query_as!(
        PersonRow,
        r#"SELECT id AS "id!", email AS "email!", name AS "name!", surname AS "surname!",
                  kind AS "kind!: Kind", abilities AS "abilities!",
                  status AS "status!: UserStatus",
                  must_change_password AS "must_change_password!", created_at AS "created_at!"
           FROM auth.accounts WHERE id = $1"#,
        id
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(User::from))
}

/// The user, with their row locked `FOR SHARE` until the transaction ends. A role or status change
/// of that user waits for this transaction, and a transaction that began after the change sees it
/// (ADR-0037): the caller reads the role in the same statement that holds the lock.
pub async fn find_user_shared(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<User>, sqlx::Error> {
    let row = sqlx::query_as!(
        PersonRow,
        r#"SELECT id AS "id!", email AS "email!", name AS "name!", surname AS "surname!",
                  kind AS "kind!: Kind", abilities AS "abilities!",
                  status AS "status!: UserStatus",
                  must_change_password AS "must_change_password!", created_at AS "created_at!"
           FROM auth.accounts WHERE id = $1
           FOR SHARE"#,
        id
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(User::from))
}

pub async fn find_users(conn: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<User>, sqlx::Error> {
    let rows = sqlx::query_as!(
        PersonRow,
        r#"SELECT id AS "id!", email AS "email!", name AS "name!", surname AS "surname!",
                  kind AS "kind!: Kind", abilities AS "abilities!",
                  status AS "status!: UserStatus",
                  must_change_password AS "must_change_password!", created_at AS "created_at!"
           FROM auth.accounts WHERE id = ANY($1)"#,
        ids
    )
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(User::from).collect())
}

pub async fn find_password_hash(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT password_hash FROM auth.identities
         WHERE user_id = $1 AND provider = 'password'",
        user_id
    )
    .fetch_optional(conn)
    .await
    .map(Option::flatten)
}

/// Replaces the password hash only if it is still `old`, so two concurrent changes (or a change
/// racing an admin reset) cannot overwrite each other silently. Returns the rows changed.
pub async fn swap_password_hash(
    conn: &mut PgConnection,
    user_id: Uuid,
    old: &str,
    new: &str,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "UPDATE auth.identities SET password_hash = $3
         WHERE user_id = $1 AND provider = 'password' AND password_hash = $2",
        user_id,
        old,
        new
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

pub async fn set_must_change_password(
    conn: &mut PgConnection,
    user_id: Uuid,
    value: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE auth.users SET must_change_password = $2, updated_at = now() WHERE id = $1",
        user_id,
        value
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn delete_other_sessions(
    conn: &mut PgConnection,
    user_id: Uuid,
    keep_session_id: Uuid,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "DELETE FROM auth.sessions WHERE user_id = $1 AND id <> $2",
        user_id,
        keep_session_id
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

/// The user's unexpired sessions after `after`, in id order, at most `limit`.
pub async fn list_sessions(
    conn: &mut PgConnection,
    user_id: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<SessionInfo>, sqlx::Error> {
    sqlx::query_as!(
        SessionInfo,
        r#"SELECT id, kind AS "kind: SessionKind", name, created_at, last_seen_at, expires_at
           FROM auth.sessions
           WHERE user_id = $1 AND expires_at > now() AND ($2::uuid IS NULL OR id > $2)
           ORDER BY id
           LIMIT $3"#,
        user_id,
        after,
        limit
    )
    .fetch_all(conn)
    .await
}

pub async fn list_users(
    conn: &mut PgConnection,
    filter: &UserFilter,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<User>, sqlx::Error> {
    // `strpos` instead of LIKE: the search text never needs escaping. Emails are stored lowercase.
    // The role of the API is a kind and whether the person may define roles (`access::role_of`).
    let (kind, admin) = match filter.role {
        None => (None, None),
        Some(Role::Admin) => (None, Some(true)),
        Some(Role::Teacher) => (Some(Kind::Staff), Some(false)),
        Some(Role::Student) => (Some(Kind::Student), Some(false)),
    };
    let rows = sqlx::query_as!(
        PersonRow,
        r#"SELECT id AS "id!", email AS "email!", name AS "name!", surname AS "surname!",
                  kind AS "kind!: Kind", abilities AS "abilities!",
                  status AS "status!: UserStatus",
                  must_change_password AS "must_change_password!", created_at AS "created_at!"
           FROM auth.accounts
           WHERE ($1::text IS NULL OR kind = $1)
             AND ($2::bool IS NULL OR ($6 = ANY(abilities)) = $2)
             AND ($3::text IS NULL OR status = $3)
             AND ($4::text IS NULL OR strpos(email, $4) > 0)
             AND ($5::uuid IS NULL OR id > $5)
           ORDER BY id
           LIMIT $7"#,
        kind.map(Kind::as_str),
        admin,
        filter.status.map(UserStatus::as_str),
        filter.email_contains.as_deref(),
        after,
        Ability::RolesDefine.as_str(),
        limit
    )
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(User::from).collect())
}

/// Locks every active full administrator until the end of the transaction and returns their ids.
/// Concurrent demotions queue here, so the last active one cannot be removed by two racing requests.
/// The person and the role they hold are both locked: a demotion deletes the role row, so a queued
/// transaction must see that row gone when it wakes, not the old one.
pub async fn lock_active_admins(conn: &mut PgConnection) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT u.id FROM auth.users u
         JOIN auth.user_roles r ON r.user_id = u.id AND r.role_id = $1
         WHERE u.status = 'active'
         ORDER BY u.id
         FOR UPDATE",
        roles::ids::FULL_ADMIN
    )
    .fetch_all(conn)
    .await
}

pub async fn update_user(
    conn: &mut PgConnection,
    id: Uuid,
    name: Option<&str>,
    surname: Option<&str>,
    role: Option<Role>,
    status: Option<UserStatus>,
) -> Result<Option<User>, sqlx::Error> {
    // A change of role is a change of kind and of the institution roles held.
    let (kind, role_id) = match role.map(roles::ids::of_role) {
        Some((kind, role_id)) => (Some(kind), Some(role_id)),
        None => (None, None),
    };
    let updated = sqlx::query_scalar!(
        "UPDATE auth.users
         SET name = COALESCE($2, name),
             surname = COALESCE($3, surname),
             kind = COALESCE($4, kind),
             status = COALESCE($5, status),
             updated_at = now()
         WHERE id = $1
         RETURNING id",
        id,
        name,
        surname,
        kind.map(Kind::as_str),
        status.map(UserStatus::as_str)
    )
    .fetch_optional(&mut *conn)
    .await?;
    if updated.is_none() {
        return Ok(None);
    }
    if let Some(role_id) = role_id {
        set_institution_roles(conn, id, role_id.as_slice()).await?;
    }
    find_user(conn, id).await
}

pub async fn delete_sessions_of(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!("DELETE FROM auth.sessions WHERE user_id = $1", user_id)
        .execute(conn)
        .await?;
    Ok(result.rows_affected())
}

/// Sets the user's password, creating the password identity if they only had another provider.
pub async fn upsert_password_hash(
    conn: &mut PgConnection,
    user_id: Uuid,
    password_hash: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO auth.identities (id, user_id, provider, subject, password_hash)
         VALUES ($1, $2, 'password', $3, $4)
         ON CONFLICT (provider, subject) DO UPDATE SET password_hash = EXCLUDED.password_hash",
        Uuid::now_v7(),
        user_id,
        user_id.to_string(),
        password_hash
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Creates the account of a self-registration: a `student` whose address is not verified. `None`
/// when the address already has an account, so concurrent registrations cannot fail each other.
pub async fn insert_registered_user(
    conn: &mut PgConnection,
    id: Uuid,
    new: &NewUser,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO auth.users (id, email, name, surname, kind, must_change_password)
         VALUES ($1, $2, $3, $4, $5, false)
         ON CONFLICT (email) DO NOTHING
         RETURNING id",
        id,
        new.email.as_str(),
        new.name.as_str(),
        new.surname.as_str(),
        Kind::Student.as_str()
    )
    .fetch_optional(conn)
    .await
}

/// The account with this address (already normalized), locked until the transaction ends.
pub async fn lock_account_by_email(
    conn: &mut PgConnection,
    email: &str,
) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as!(
        AccountRow,
        r#"SELECT id AS "id!", email AS "email!", name AS "name!", surname AS "surname!",
                  kind AS "kind!: Kind", abilities AS "abilities!",
                  status AS "status!: UserStatus",
                  email_verified_at IS NOT NULL AS "email_verified!"
           FROM auth.accounts WHERE email = $1 FOR UPDATE"#,
        email
    )
    .fetch_optional(conn)
    .await
}

pub async fn find_account(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as!(
        AccountRow,
        r#"SELECT id AS "id!", email AS "email!", name AS "name!", surname AS "surname!",
                  kind AS "kind!: Kind", abilities AS "abilities!",
                  status AS "status!: UserStatus",
                  email_verified_at IS NOT NULL AS "email_verified!"
           FROM auth.accounts WHERE id = $1"#,
        id
    )
    .fetch_optional(conn)
    .await
}

pub async fn update_names(
    conn: &mut PgConnection,
    id: Uuid,
    name: &str,
    surname: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE auth.users SET name = $2, surname = $3, updated_at = now() WHERE id = $1",
        id,
        name,
        surname
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn mark_email_verified(conn: &mut PgConnection, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE auth.users
         SET email_verified_at = COALESCE(email_verified_at, now()), updated_at = now()
         WHERE id = $1",
        id
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Voids the unused tokens of a user and purpose; returns how many there were.
pub async fn void_email_tokens(
    conn: &mut PgConnection,
    user_id: Uuid,
    purpose: TokenPurpose,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "UPDATE auth.email_tokens SET used_at = now()
         WHERE user_id = $1 AND purpose = $2 AND used_at IS NULL",
        user_id,
        purpose.as_str()
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

pub async fn insert_email_token(
    conn: &mut PgConnection,
    user_id: Uuid,
    purpose: TokenPurpose,
    token_hash: &[u8],
    lifetime_secs: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO auth.email_tokens (id, user_id, purpose, token_hash, expires_at)
         VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))",
        Uuid::now_v7(),
        user_id,
        purpose.as_str(),
        token_hash,
        lifetime_secs as f64
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Uses the token up: one conditional update, so of two requests with the same token exactly one
/// gets the user id. `None`: unknown, used or expired.
pub async fn consume_email_token(
    conn: &mut PgConnection,
    token_hash: &[u8],
    purpose: TokenPurpose,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "UPDATE auth.email_tokens SET used_at = now()
         WHERE token_hash = $1 AND purpose = $2 AND used_at IS NULL AND expires_at > now()
         RETURNING user_id",
        token_hash,
        purpose.as_str()
    )
    .fetch_optional(conn)
    .await
}

/// The account a usable token belongs to, without using the token up.
pub async fn find_token_account(
    conn: &mut PgConnection,
    token_hash: &[u8],
    purpose: TokenPurpose,
) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as!(
        AccountRow,
        r#"SELECT u.id AS "id!", u.email AS "email!", u.name AS "name!", u.surname AS "surname!",
                  u.kind AS "kind!: Kind", u.abilities AS "abilities!",
                  u.status AS "status!: UserStatus",
                  u.email_verified_at IS NOT NULL AS "email_verified!"
           FROM auth.email_tokens t
           JOIN auth.accounts u ON u.id = t.user_id
           WHERE t.token_hash = $1 AND t.purpose = $2 AND t.used_at IS NULL AND t.expires_at > now()"#,
        token_hash,
        purpose.as_str()
    )
    .fetch_optional(conn)
    .await
}

/// Stores one started Google sign-in and forgets the expired ones (ADR-0047). It is tied to a browser or
/// to an app (ADR-0062), never both.
pub async fn insert_oauth_state(
    conn: &mut PgConnection,
    state_hash: &[u8],
    browser_hash: Option<&[u8]>,
    app_challenge: Option<&[u8]>,
    nonce: &str,
    pkce_verifier: &str,
    lifetime_secs: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM auth.oauth_states WHERE expires_at < now()")
        .execute(&mut *conn)
        .await?;
    sqlx::query!(
        "INSERT INTO auth.oauth_states
             (state_hash, browser_hash, app_challenge, nonce, pkce_verifier, expires_at)
         VALUES ($1, $2, $3, $4, $5, now() + make_interval(secs => $6))",
        state_hash,
        browser_hash,
        app_challenge,
        nonce,
        pkce_verifier,
        lifetime_secs as f64
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// What a started sign-in remembered.
pub struct TakenState {
    pub nonce: String,
    pub pkce_verifier: String,
    /// Set when an app started it.
    pub app_challenge: Option<Vec<u8>>,
}

/// Reads and deletes the state in one statement, so it can be used once. A browser's attempt matches
/// only for the browser that started it; an app's attempt needs no cookie (the app holds the secret).
/// Both only before they expire.
pub async fn take_oauth_state(
    conn: &mut PgConnection,
    state_hash: &[u8],
    browser_hash: Option<&[u8]>,
) -> Result<Option<TakenState>, sqlx::Error> {
    let row = sqlx::query!(
        "DELETE FROM auth.oauth_states
         WHERE state_hash = $1 AND expires_at > now()
           AND (app_challenge IS NOT NULL OR browser_hash = $2)
         RETURNING nonce, pkce_verifier, app_challenge",
        state_hash,
        browser_hash
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|row| TakenState {
        nonce: row.nonce,
        pkce_verifier: row.pkce_verifier,
        app_challenge: row.app_challenge,
    }))
}

/// Keeps the handoff of a finished app sign-in and forgets the expired ones.
pub async fn insert_app_handoff(
    conn: &mut PgConnection,
    code_hash: &[u8],
    user_id: Uuid,
    app_challenge: &[u8],
    lifetime_secs: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM auth.app_handoffs WHERE expires_at < now()")
        .execute(&mut *conn)
        .await?;
    sqlx::query!(
        "INSERT INTO auth.app_handoffs (code_hash, user_id, app_challenge, expires_at)
         VALUES ($1, $2, $3, now() + make_interval(secs => $4))",
        code_hash,
        user_id,
        app_challenge,
        lifetime_secs as f64
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Reads and deletes a handoff, whoever asks and whatever they bring with it: a code that is guessed at
/// is spent, and the one that matches is used once.
pub async fn take_app_handoff(
    conn: &mut PgConnection,
    code_hash: &[u8],
) -> Result<Option<(Uuid, Vec<u8>)>, sqlx::Error> {
    let row = sqlx::query!(
        "DELETE FROM auth.app_handoffs WHERE code_hash = $1 AND expires_at > now()
         RETURNING user_id, app_challenge",
        code_hash
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|row| (row.user_id, row.app_challenge)))
}

/// The user a Google subject is linked to, locked with the row of the identity.
pub async fn find_google_user(
    conn: &mut PgConnection,
    subject: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT user_id FROM auth.identities WHERE provider = 'google' AND subject = $1",
        subject
    )
    .fetch_optional(conn)
    .await
}

pub async fn insert_google_identity(
    conn: &mut PgConnection,
    user_id: Uuid,
    subject: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO auth.identities (id, user_id, provider, subject)
         VALUES ($1, $2, 'google', $3)",
        Uuid::now_v7(),
        user_id,
        subject
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn delete_password_identity(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM auth.identities WHERE user_id = $1 AND provider = 'password'",
        user_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Locks the user `FOR SHARE` and says whether the account is active (ADR-0038).
pub async fn lock_active_user(conn: &mut PgConnection, user_id: Uuid) -> Result<bool, sqlx::Error> {
    let row = sqlx::query_scalar!(
        r#"SELECT 1 AS "locked!" FROM auth.users
           WHERE id = $1 AND status = 'active' FOR SHARE"#,
        user_id
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.is_some())
}

pub async fn find_account_by_email(
    conn: &mut PgConnection,
    email: &str,
) -> Result<Option<AccountRow>, sqlx::Error> {
    sqlx::query_as!(
        AccountRow,
        r#"SELECT id AS "id!", email AS "email!", name AS "name!", surname AS "surname!",
                  kind AS "kind!: Kind", abilities AS "abilities!",
                  status AS "status!: UserStatus",
                  email_verified_at IS NOT NULL AS "email_verified!"
           FROM auth.accounts WHERE email = $1"#,
        email
    )
    .fetch_optional(conn)
    .await
}

pub async fn prune_expired_sessions(
    conn: &mut PgConnection,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "DELETE FROM auth.sessions
         WHERE id IN (
             SELECT id FROM auth.sessions WHERE expires_at <= $1 LIMIT $2
         )",
        now,
        limit
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}

pub async fn prune_email_tokens(
    conn: &mut PgConnection,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query!(
        "DELETE FROM auth.email_tokens
         WHERE id IN (
             SELECT id FROM auth.email_tokens
             WHERE expires_at <= $1 OR used_at IS NOT NULL
             LIMIT $2
         )",
        now,
        limit
    )
    .execute(conn)
    .await?;
    Ok(result.rows_affected())
}
