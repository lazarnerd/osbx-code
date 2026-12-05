//! `osbx-code-server` library modules — exposed for both the binary entrypoint and tests.

pub mod auth;
pub mod brain;
pub mod config;
pub mod db;
pub mod error;
pub mod hub;
pub mod routes;
pub mod state;

pub use routes::build_router;
