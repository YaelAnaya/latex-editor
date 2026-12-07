//! SyncTeX navigation and page geometry (BACKEND_SCHEMA §3–§4, M5-03).
//!
//! Coordinates are SyncTeX's, as the CLI reports them (owner decision D6):
//! big points (1/72 in), origin at the top-left corner of the page's
//! **MediaBox**, y growing downwards, before any `/Rotate`. The frontend does
//! the single transform to the rendered page with [`PageBoxes`] (PDF.js does
//! not expose the MediaBox).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Input of `sync_forward`: where a source line is in the PDF. `path` must be
/// a file of the Artifact's Build (its manifest) and unchanged on disk; the
/// frontend refuses first when the open buffer is dirty or its `diskHash`
/// differs from the compiled one (no buffer hash crosses IPC).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct SyncForwardInput {
    pub project_id: String,
    pub artifact_id: String,
    /// Project-relative path, spelled as `fs_list` lists it.
    pub path: String,
    /// One-based line, as SyncTeX counts.
    pub line: u32,
    /// One-based column. Accepted and ignored: no engine records columns
    /// (`Column:-1`), so the CLI gets its "not relevant" value (0) and the
    /// result is the line's box.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub column: Option<u32>,
}

/// A forward result: the box of a typeset line (a whole line, not a word).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SyncBox {
    /// One-based page.
    pub page: u32,
    /// Left edge (SyncTeX `h`), in points from the MediaBox's left edge.
    pub x: f64,
    /// Top edge (SyncTeX `v - H`), in points down from the MediaBox's top edge.
    pub y: f64,
    pub width: f64,
    /// Height above the baseline (SyncTeX has no depth); may be 0.
    pub height: f64,
}

/// Input of `sync_inverse`: which source lines are at a point of a page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct SyncInverseInput {
    pub project_id: String,
    pub artifact_id: String,
    /// One-based page.
    pub page: u32,
    /// The point in SyncTeX space (points from the MediaBox's top-left, y down).
    pub x: f64,
    pub y: f64,
}

/// A page's geometry (`artifact_page_boxes`), one per page in order.
/// Rectangles are `[x0, y0, x1, y1]` in PDF user space (points, origin at
/// the bottom-left, `x0 < x1`, `y0 < y1`), inherited through `/Parent`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PageBoxes {
    /// The MediaBox: SyncTeX's origin is its top-left corner.
    pub media: [f64; 4],
    /// The CropBox clipped to the MediaBox (the MediaBox when absent): what
    /// PDF.js shows (`page.view`).
    pub crop: [f64; 4],
    /// `/Rotate`: 0, 90, 180 or 270.
    pub rotate: u16,
}

/// An inverse result: a line of a Project file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SyncLocation {
    /// Project-relative path (always a file of the Artifact's Build, inside the Project Folder).
    pub path: String,
    /// One-based line.
    pub line: u32,
    /// One-based column; null when the engine recorded none (always, today).
    pub column: Option<u32>,
}
