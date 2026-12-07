//! Domain layer: models and policies with no I/O (TRD §1, hexagonal).
//! No dependencies besides `std`; scripts/check-layers.sh enforces it.

pub mod build;
pub mod document;
pub mod ids;
pub mod link;
pub mod logparse;
pub mod magic;
pub mod paths;
pub mod pdf;
pub mod product;
pub mod project;
pub mod settings;
pub mod synctex;
pub mod template;
pub mod toolchain;
pub mod trust;
pub mod viewer;
