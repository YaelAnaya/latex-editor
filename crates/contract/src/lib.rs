//! The IPC contract (BACKEND_SCHEMA §3–§5). Plain data only: no behaviour, no
//! framework types. Every type derives `TS`; `cargo test -p contract` writes the
//! TypeScript to `app/src/shared/ipc/generated/` and CI fails on drift.

pub mod error;
pub mod event;
pub mod settings;
pub mod system;
pub mod toolchain;
pub mod trust;

/// Commands exposed by the backend. The frontend mock must implement exactly these.
pub const COMMANDS: &[&str] = &[
    "app_info",
    "settings_get",
    "settings_update",
    "log_csp_violation",
    "toolchain_detect",
    "toolchain_set_path",
    "project_capabilities",
    "project_set_trust",
];

#[cfg(test)]
mod fixtures;
