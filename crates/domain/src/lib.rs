//! Domain layer: models and policies with no I/O (TRD §1, hexagonal).
//! No dependencies besides `std`; scripts/check-layers.sh enforces it.

pub mod ids;
pub mod product;
pub mod project;
pub mod settings;
pub mod toolchain;
pub mod trust;
