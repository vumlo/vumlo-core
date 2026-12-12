//! The role catalog (ADR-0101): the roles of the institution on three levels (institution, unit and
//! course), the abilities each holds, and the ids of the built-in ones. Abilities are stored as text,
//! so a module's own (`mod.thing`) lives beside the core's, and what resolves a role ignores a name
//! no one registered. The layers above read a role's abilities through `roles.role_abilities_of` and
//! write them only through the functions here.

mod error;
pub mod ids;
mod model;
mod repo;
mod routes;
mod state;

pub use error::RolesError;
pub use model::CatalogRole;
pub use repo::{abilities_of, all_of_level, list, lock_abilities, replace_core_abilities};
pub use routes::router;
pub use state::RolesState;

#[cfg(test)]
mod tests;
