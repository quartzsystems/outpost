// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

/// Database errors. `NotFound`, `Conflict` and `Invalid` are expected outcomes callers map
/// to API responses; everything else is an internal failure.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not found")]
    NotFound,
    #[error("conflict: {0}")]
    Conflict(&'static str),
    /// The input names something that does not exist, such as an unknown
    /// company; a validation failure.
    #[error("invalid: {0}")]
    Invalid(&'static str),
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    #[error(transparent)]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("stored data is invalid: {0}")]
    Corrupt(String),
}

impl Error {
    /// Whether the database answered and said no: with other data it might
    /// have worked.
    pub fn is_refusal(&self) -> bool {
        matches!(self, Self::Sqlx(sqlx::Error::Database(_)))
    }
}
