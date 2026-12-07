//! The persisted PDF viewer state (M5-02, BACKEND_SCHEMA §2 `viewer_json`):
//! per Main Document, the page at the top of the view, the fraction of that
//! page scrolled past and the zoom (a fit mode or a scale). It comes from the
//! renderer and goes back to it on the next start, so every value is checked
//! here before it is stored and again when it is read: a bad entry must not
//! make the viewer jump to an absurd page or an unusable zoom.

use crate::paths;

/// At most this many Main Documents per Project (a Project rarely has more
/// than a handful; the cap bounds the stored JSON).
pub const MAX_ENTRIES: usize = 256;
/// The longest Main Document key, in bytes.
pub const MAX_KEY_BYTES: usize = 1024;
/// Pages are one-based; no real PDF of a LaTeX Project gets near this.
pub const MAX_PAGE: u32 = 100_000;
/// The viewer's zoom range (25 %–400 %).
pub const MIN_SCALE: f64 = 0.25;
pub const MAX_SCALE: f64 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zoom {
    FitWidth,
    FitPage,
    /// 1 = 100 %.
    Scale(f64),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    /// One-based.
    pub page: u32,
    /// Fraction of the page's height scrolled past, 0..=1.
    pub offset: f64,
    pub zoom: Zoom,
}

/// Why a viewer state was refused: the offending field and a short reason
/// (both end up in the `INVALID_ARGUMENT` details, never user text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewerError {
    pub field: &'static str,
    pub reason: &'static str,
}

fn err(field: &'static str, reason: &'static str) -> ViewerError {
    ViewerError { field, reason }
}

/// A Main Document key: a valid Project path ending in `.tex` (any case).
pub fn check_key(key: &str) -> Result<(), ViewerError> {
    if key.len() > MAX_KEY_BYTES {
        return Err(err("viewers", "a Main Document path is too long"));
    }
    paths::validate(key).map_err(|_| err("viewers", "not a valid Project path"))?;
    let tex = key
        .len()
        .checked_sub(4)
        .and_then(|i| key.get(i..))
        .is_some_and(|ext| ext.eq_ignore_ascii_case(".tex"));
    if !tex {
        return Err(err("viewers", "a Main Document is a .tex file"));
    }
    Ok(())
}

/// Page, offset and zoom within their ranges; every number finite.
pub fn check_position(p: &Position) -> Result<(), ViewerError> {
    if !(1..=MAX_PAGE).contains(&p.page) {
        return Err(err("page", "must be within 1..=100000"));
    }
    if !p.offset.is_finite() || !(0.0..=1.0).contains(&p.offset) {
        return Err(err("offset", "must be a finite number within 0..=1"));
    }
    if let Zoom::Scale(s) = p.zoom
        && (!s.is_finite() || !(MIN_SCALE..=MAX_SCALE).contains(&s))
    {
        return Err(err(
            "zoom",
            "must be fitWidth, fitPage or a number within 0.25..=4",
        ));
    }
    Ok(())
}

/// The whole map, as `viewer_state_put` replaces it.
pub fn validate<'a>(
    entries: impl ExactSizeIterator<Item = (&'a str, &'a Position)>,
) -> Result<(), ViewerError> {
    if entries.len() > MAX_ENTRIES {
        return Err(err("viewers", "at most 256 Main Documents"));
    }
    for (key, p) in entries {
        check_key(key)?;
        check_position(p)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: Position = Position {
        page: 3,
        offset: 0.4,
        zoom: Zoom::FitWidth,
    };

    fn one(key: &str, p: Position) -> Result<(), ViewerError> {
        validate([(key, &p)].into_iter())
    }

    #[test]
    fn accepts_fit_modes_scales_and_project_paths() {
        for zoom in [
            Zoom::FitWidth,
            Zoom::FitPage,
            Zoom::Scale(0.25),
            Zoom::Scale(1.5),
            Zoom::Scale(4.0),
        ] {
            assert_eq!(one("main.tex", Position { zoom, ..OK }), Ok(()));
        }
        for key in ["main.tex", "capítulos/sección con espacios.tex", "A.TEX"] {
            assert_eq!(one(key, OK), Ok(()), "{key}");
        }
        for (page, offset) in [(1, 0.0), (MAX_PAGE, 1.0)] {
            assert_eq!(one("m.tex", Position { page, offset, ..OK }), Ok(()));
        }
        assert_eq!(validate(std::iter::empty()), Ok(()));
    }

    #[test]
    fn rejects_bad_main_document_keys() {
        let long = format!("{}.tex", "a/".repeat(MAX_KEY_BYTES / 2));
        for key in [
            "",
            "../x.tex",
            "/abs.tex",
            "main.txt",
            "main",
            "tex",
            ".git/x.tex",
            "a\\b.tex",
            "C:/x.tex",
            "x\n.tex",
            long.as_str(),
        ] {
            assert_eq!(one(key, OK).map_err(|e| e.field), Err("viewers"), "{key:?}");
        }
    }

    #[test]
    fn rejects_out_of_range_and_non_finite_numbers() {
        let cases = [
            (Position { page: 0, ..OK }, "page"),
            (
                Position {
                    page: MAX_PAGE + 1,
                    ..OK
                },
                "page",
            ),
            (
                Position {
                    offset: -0.01,
                    ..OK
                },
                "offset",
            ),
            (Position { offset: 1.01, ..OK }, "offset"),
            (
                Position {
                    offset: f64::NAN,
                    ..OK
                },
                "offset",
            ),
            (
                Position {
                    offset: f64::INFINITY,
                    ..OK
                },
                "offset",
            ),
            (
                Position {
                    zoom: Zoom::Scale(0.2),
                    ..OK
                },
                "zoom",
            ),
            (
                Position {
                    zoom: Zoom::Scale(4.01),
                    ..OK
                },
                "zoom",
            ),
            (
                Position {
                    zoom: Zoom::Scale(f64::NAN),
                    ..OK
                },
                "zoom",
            ),
            (
                Position {
                    zoom: Zoom::Scale(f64::INFINITY),
                    ..OK
                },
                "zoom",
            ),
            (
                Position {
                    zoom: Zoom::Scale(f64::NEG_INFINITY),
                    ..OK
                },
                "zoom",
            ),
        ];
        for (p, field) in cases {
            assert_eq!(one("main.tex", p).map_err(|e| e.field), Err(field), "{p:?}");
        }
    }

    #[test]
    fn caps_the_number_of_main_documents() {
        let keys: Vec<String> = (0..=MAX_ENTRIES).map(|i| format!("d{i}.tex")).collect();
        let at_cap = keys[..MAX_ENTRIES].iter().map(|k| (k.as_str(), &OK));
        assert_eq!(validate(at_cap), Ok(()));
        let over = keys.iter().map(|k| (k.as_str(), &OK));
        assert_eq!(validate(over).map_err(|e| e.field), Err("viewers"));
    }
}
