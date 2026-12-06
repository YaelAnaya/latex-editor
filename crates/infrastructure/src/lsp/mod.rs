//! TexLab language server behind a restricted bridge (TRD §4, ADR-0011).
//! The bridge is the security boundary: method allowlist, Project Folder
//! confinement of every URI, server requests answered here, results filtered.

mod bridge;
pub mod docs;
pub mod framing;
pub mod policy;

pub use bridge::{Bridge, BridgeConfig, LspError, LspState, texlab_settings};
