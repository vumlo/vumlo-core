use access::{Ability, AbilitySet};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::RolesError;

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
