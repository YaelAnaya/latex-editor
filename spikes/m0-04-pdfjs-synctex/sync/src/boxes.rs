//! Page geometry PDF.js does not expose: MediaBox (SyncTeX's origin), CropBox
//! (PDF.js's `view`) and /Rotate, with PDF inheritance through /Parent.

use anyhow::{anyhow, Result};
use lopdf::{Dictionary, Document, Object};
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PageBoxes {
    /// [x0, y0, x1, y1] in PDF user space, normalized so x0<x1, y0<y1.
    pub media: [f64; 4],
    /// CropBox clipped to the MediaBox (defaults to the MediaBox).
    pub crop: [f64; 4],
    /// /Rotate normalized to 0, 90, 180 or 270.
    pub rotate: i32,
}

fn inherited<'a>(doc: &'a Document, mut dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    for _ in 0..64 {
        if let Ok(v) = dict.get(key) {
            return doc.dereference(v).ok().map(|(_, o)| o);
        }
        let parent = dict.get(b"Parent").ok()?.as_reference().ok()?;
        dict = doc.get_object(parent).ok()?.as_dict().ok()?;
    }
    None
}

fn rect(doc: &Document, o: &Object) -> Option<[f64; 4]> {
    let a = o.as_array().ok()?;
    if a.len() != 4 {
        return None;
    }
    let mut v = [0f64; 4];
    for (i, x) in a.iter().enumerate() {
        let x = doc.dereference(x).ok()?.1;
        v[i] = x.as_float().ok()? as f64;
    }
    Some([v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])])
}

pub fn page_boxes(pdf: &Path) -> Result<Vec<PageBoxes>> {
    let doc = Document::load(pdf)?;
    let mut out = Vec::new();
    for (_, id) in doc.get_pages() {
        let page = doc.get_object(id)?.as_dict()?;
        let media = inherited(&doc, page, b"MediaBox").and_then(|o| rect(&doc, o)).unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let crop = inherited(&doc, page, b"CropBox").and_then(|o| rect(&doc, o)).unwrap_or(media);
        let crop = [crop[0].max(media[0]), crop[1].max(media[1]), crop[2].min(media[2]), crop[3].min(media[3])];
        let rotate = inherited(&doc, page, b"Rotate").and_then(|o| o.as_i64().ok()).unwrap_or(0);
        if rotate % 90 != 0 {
            return Err(anyhow!("invalid /Rotate {rotate}"));
        }
        out.push(PageBoxes { media, crop, rotate: (rotate.rem_euclid(360)) as i32 });
    }
    Ok(out)
}
