use access::{Ability, AbilitySet, Level};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{CatalogRole, RolesError};

/// The roles of the catalog, institution first, then unit, then course; within a level by key or name.
/// Only the roles of `level` when it is given.
pub async fn list(
    conn: &mut PgConnection,
    level: Option<Level>,
) -> Result<Vec<CatalogRole>, RolesError> {
    let rows = sqlx::query_as!(
        CatalogRole,
        r#"SELECT id, level AS "level: Level", key, name, class
           FROM roles.roles
           WHERE $1::text IS NULL OR level = $1
           ORDER BY CASE level WHEN 'institution' THEN 0 WHEN 'unit' THEN 1 ELSE 2 END,
                    COALESCE(key, name), id"#,
        level.map(Level::as_str)
    )
    .fetch_all(conn)
    .await?;
    Ok(rows)
}

/// Is every one of these ids a role of the catalog at this `level`? A person can hold only institution
/// roles, a unit grant only unit roles; a role of another level, and an id that is no role, are not.
pub async fn all_of_level(
    conn: &mut PgConnection,
    ids: &[Uuid],
    level: Level,
) -> Result<bool, RolesError> {
    let mut distinct = ids.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    let found = sqlx::query_scalar!(
        r#"SELECT count(*) AS "found!" FROM roles.roles WHERE id = ANY($1) AND level = $2"#,
        &distinct[..],
        level.as_str()
    )
    .fetch_one(conn)
    .await?;
    Ok(usize::try_from(found).is_ok_and(|found| found == distinct.len()))
}

/// The core abilities the role holds. A stored name that is no [`Ability`] (a module's own) is not
/// the core's to resolve: it is ignored here, and grants nothing.
pub async fn abilities_of(
    conn: &mut PgConnection,
    role_id: Uuid,
) -> Result<AbilitySet, RolesError> {
    let names = sqlx::query_scalar!(
        "SELECT ability FROM roles.role_abilities WHERE role_id = $1",
        role_id
    )
    .fetch_all(conn)
    .await?;
    Ok(names
        .iter()
        .filter_map(|name| name.parse::<Ability>().ok())
        .fold(AbilitySet::EMPTY, |set, ability| {
            set.union(AbilitySet::of(&[ability]))
        }))
}

/// Blocks other writers of the abilities until the transaction ends (readers still pass), so two
/// replacements of one role are applied one after the other and not merged. Call it before the
/// first read that a replacement depends on.
pub async fn lock_abilities(conn: &mut PgConnection) -> Result<(), RolesError> {
    sqlx::query!("LOCK TABLE roles.role_abilities IN SHARE ROW EXCLUSIVE MODE")
        .execute(conn)
        .await?;
    Ok(())
}

/// Replaces the core abilities of the role by exactly these. A row whose name is no core ability
/// stays: it is a module's, and not ours to delete.
pub async fn replace_core_abilities(
    conn: &mut PgConnection,
    role_id: Uuid,
    abilities: AbilitySet,
) -> Result<(), RolesError> {
    let core = Ability::ALL.map(|ability| ability.as_str().to_owned());
    let wanted: Vec<String> = abilities
        .iter()
        .map(|ability| ability.as_str().to_owned())
        .collect();
    sqlx::query!(
        "DELETE FROM roles.role_abilities WHERE role_id = $1 AND ability = ANY($2)",
        role_id,
        &core[..]
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO roles.role_abilities (role_id, ability)
         SELECT $1, ability FROM unnest($2::text[]) AS ability",
        role_id,
        &wanted[..]
    )
    .execute(conn)
    .await?;
    Ok(())
}
