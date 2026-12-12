//! The role catalog as the API shows it (ADR-0101): which roles exist, so that a screen can name the
//! role ids a person, a unit or a course member holds.

use garde::Validate;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

/// Where a role is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum RoleLevel {
    /// At the institution: held by a person.
    Institution,
    /// On a unit and the units below it.
    Unit,
    /// In a course.
    Course,
}

/// A role of the catalog. A built-in role has a `key` that a screen words in its own language; a role
/// an administrator made has a `name`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CatalogRole {
    pub id: Uuid,
    pub level: RoleLevel,
    pub key: Option<String>,
    pub name: Option<String>,
    /// Course roles only: `staff` or `learner`.
    pub class: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RoleList {
    pub items: Vec<CatalogRole>,
}

#[derive(Debug, Clone, Default, Deserialize, Validate, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListRolesQuery {
    /// Only the roles of this level; every role without it.
    #[garde(skip)]
    pub level: Option<RoleLevel>,
}
