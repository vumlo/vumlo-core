use access::Level;
use uuid::Uuid;

/// A role of the catalog as a list shows it. A built-in role has a `key`; a role an administrator
/// made has a `name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogRole {
    pub id: Uuid,
    pub level: Level,
    pub key: Option<String>,
    pub name: Option<String>,
    /// Course roles: `staff` or `learner`.
    pub class: Option<String>,
}
