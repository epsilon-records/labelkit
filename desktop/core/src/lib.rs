//! LabelKit's catalogue core, shared by the desktop app and its tests.
//!
//! Local-first (labelkit 0062, 0064): the catalogue is a SQLite file on the user's machine,
//! usable offline; sync and delivery plug in on top later.

pub mod checks;
pub mod contracts;
pub mod db;
pub mod ern_export;
pub mod ern_import;
pub mod ids;
pub mod model;
pub mod pdf;
pub mod readiness;
pub mod royalties;

pub use db::{Catalogue, Owner};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("{0} not found")]
    NotFound(String),
    #[error("this release has been sent to stores and can no longer be changed")]
    Locked,
    #[error("database: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("file: {0}")]
    Io(#[from] std::io::Error),
    #[error("data: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
