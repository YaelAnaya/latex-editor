//! The IPC contract (BACKEND_SCHEMA §3–§5). Plain data only: no behaviour, no
//! framework types. Every type derives `TS`; `cargo test -p contract` writes the
//! TypeScript to `app/src/shared/ipc/generated/` and CI fails on drift.

pub mod artifact;
pub mod build;
pub mod diagnostics;
pub mod documents;
pub mod error;
pub mod event;
pub mod files;
pub mod lsp;
pub mod session;
pub mod settings;
pub mod sync;
pub mod system;
pub mod toolchain;
pub mod trust;
pub mod workspace;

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
    "project_list",
    "project_open_dialog",
    "project_open_recent",
    "project_create_dialog",
    "project_locate_dialog",
    "project_set_main_document",
    "project_close",
    "fs_list",
    "fs_create",
    "fs_rename",
    "fs_delete_preview",
    "fs_delete",
    "fs_reveal",
    "fs_read_text",
    "fs_convert_utf8",
    "fs_save",
    "fs_save_all",
    "session_get",
    "session_put",
    "draft_put",
    "draft_list",
    "draft_discard",
    "app_close_resolve",
    "lsp_start",
    "lsp_stop",
    "lsp_restart",
    "lsp_connect",
    "lsp_send",
    "project_update_settings",
    "build_request",
    "build_cancel",
    "build_status",
    "artifact_status",
    "artifact_get",
    "artifact_read_pdf",
    "artifact_ack",
    "build_logs",
    "sync_forward",
    "sync_inverse",
    "artifact_page_boxes",
    "artifact_export",
    "viewer_state_get",
    "viewer_state_put",
    "system_open_url",
];

#[cfg(test)]
mod fixtures;
