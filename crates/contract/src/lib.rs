//! The IPC contract (BACKEND_SCHEMA §3–§5). Plain data only: no behaviour, no
//! framework types. Every type derives `TS`; `cargo test -p contract` writes the
//! TypeScript to `app/src/shared/ipc/generated/` and CI fails on drift.

pub mod error;
pub mod event;
pub mod settings;
pub mod system;

/// Commands exposed by the backend. The frontend mock must implement exactly these.
pub const COMMANDS: &[&str] = &[
    "app_info",
    "settings_get",
    "settings_update",
    "log_csp_violation",
];

#[cfg(test)]
mod fixtures;
