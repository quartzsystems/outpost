// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The signed-in session of a request.

use std::sync::Arc;

use axum::{extract::FromRequestParts, http::request::Parts};

use crate::ApiError;

/// The authenticated session of the current request, put in place by
/// `api`'s session middleware on every protected route.
#[derive(Debug, Clone)]
pub struct CurrentSession(pub Arc<db::sessions::ActiveSession>);

impl CurrentSession {
    pub fn user(&self) -> &model::User {
        &self.0.user
    }

    /// What the user may do.
    pub fn access(&self) -> &model::Access {
        &self.0.access
    }

    /// The companies the user may access; `None` for all of them.
    pub fn companies(&self) -> Option<Vec<model::CompanyId>> {
        match &self.access().companies {
            model::CompanyAccess::All => None,
            model::CompanyAccess::Only(companies) => Some(companies.iter().copied().collect()),
        }
    }

    /// The actor for authorization decisions.
    pub fn actor(&self) -> authz::Actor<'_> {
        authz::Actor {
            user_id: self.0.user.id,
            role: self.0.user.role,
            access: &self.0.access,
        }
    }

    /// Checks `action` on `resource` for this session's user.
    pub fn authorize(
        &self,
        action: authz::Action,
        resource: authz::Resource,
    ) -> Result<(), ApiError> {
        Ok(authz::authorize(&self.actor(), action, resource)?)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for CurrentSession {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<CurrentSession>()
            .cloned()
            .ok_or_else(|| ApiError::unauthorized("Sign in required."))
    }
}
