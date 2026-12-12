//! The one route of the catalog: which roles exist (ADR-0101). The role ids a person, a unit or a
//! course member holds are named by it; the catalog is no secret from anyone who is signed in.

use access::{Actor, ActorSource, Level};
use api_types::{CatalogRole, ListRolesQuery, ProblemDetails, RoleLevel, RoleList};
use axum::Json;
use axum::extract::{FromRef, State};
use common::{ApiError, ValidQuery};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{RolesError, repo, state::RolesState};

/// The routes of the layer, to be merged under `/api/v1`.
pub fn router<S>() -> OpenApiRouter<S>
where
    S: ActorSource + Clone + Send + Sync + 'static,
    RolesState: FromRef<S>,
{
    OpenApiRouter::new().routes(routes!(list_roles))
}

fn level_of(level: RoleLevel) -> Level {
    match level {
        RoleLevel::Institution => Level::Institution,
        RoleLevel::Unit => Level::Unit,
        RoleLevel::Course => Level::Course,
    }
}

fn api_level(level: Level) -> RoleLevel {
    match level {
        Level::Institution => RoleLevel::Institution,
        Level::Unit => RoleLevel::Unit,
        Level::Course => RoleLevel::Course,
    }
}

/// The roles of the catalog, by level and then by key or name; the ones of one level with `level`.
/// Any signed-in person may read it: a screen names the roles it shows by it.
#[utoipa::path(
    get,
    path = "/roles",
    tag = "roles",
    security(("cookie" = []), ("bearer" = []), ("console" = [])),
    params(ListRolesQuery),
    responses(
        (status = 200, description = "The roles", body = RoleList),
        (status = 401, description = "Not logged in", body = ProblemDetails,
            content_type = "application/problem+json"),
    )
)]
pub(crate) async fn list_roles(
    State(state): State<RolesState>,
    _actor: Actor,
    ValidQuery(query): ValidQuery<ListRolesQuery>,
) -> Result<Json<RoleList>, ApiError> {
    let mut conn = state.db.acquire().await.map_err(RolesError::from)?;
    let roles = repo::list(&mut conn, query.level.map(level_of)).await?;
    Ok(Json(RoleList {
        items: roles
            .into_iter()
            .map(|role| CatalogRole {
                id: role.id,
                level: api_level(role.level),
                key: role.key,
                name: role.name,
                class: role.class,
            })
            .collect(),
    }))
}
