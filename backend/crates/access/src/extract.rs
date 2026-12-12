//! Turns a request into an `Actor`. Who a request belongs to is the business of whoever holds the
//! sessions; this module only asks (`ActorSource`) and builds the `Actor` from the answer, so the
//! one place that can build an `Actor` is here.

use std::future::Future;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use common::{ApiError, Kind};
use uuid::Uuid;

use super::{AbilitySet, AccessError, Actor, Audience, PendingActor};

/// The actor a resolved session stands for: the kind and the institution abilities the owner of the
/// sessions read from the catalog for this request.
fn actor_of(who: Authenticated) -> Actor {
    Actor::new(
        who.user_id,
        who.kind,
        who.abilities,
        who.session_id,
        who.audience,
    )
}

/// A request's session, resolved by whoever holds the sessions.
#[derive(Debug, Clone)]
pub struct Authenticated {
    pub user_id: Uuid,
    pub kind: Kind,
    /// What the person's institution roles give them, as of this request.
    pub abilities: AbilitySet,
    pub session_id: Uuid,
    /// The door the session came through (ADR-0095).
    pub audience: Audience,
    /// The user signed in with a temporary password they still have to change.
    pub must_change_password: bool,
}

/// What the state of the application has to offer for a request to become an `Actor`: it finds
/// the credential, checks it and answers with the session. A missing or bad credential is the
/// error response.
pub trait ActorSource: Send + Sync {
    fn authenticate(
        &self,
        parts: &Parts,
    ) -> impl Future<Output = Result<Authenticated, ApiError>> + Send;
}

/// A user who may act: valid session, active account, no password change pending.
impl<S: ActorSource> FromRequestParts<S> for Actor {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let who = state.authenticate(parts).await?;
        if who.must_change_password {
            return Err(AccessError::PasswordChangeRequired.into());
        }
        Ok(actor_of(who))
    }
}

/// Like `Actor`, but also accepts a user who still has to change a temporary password.
/// Only logout, `GET /me` and change password may use it.
impl<S: ActorSource> FromRequestParts<S> for PendingActor {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let who = state.authenticate(parts).await?;
        Ok(Self(actor_of(who)))
    }
}
