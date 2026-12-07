//! Application layer: use cases orchestrating the domain through ports
//! (traits implemented by `infrastructure`). No framework types here.

pub mod app_info;
pub mod artifact;
pub mod build;
pub mod error;
pub mod latexmk;
pub mod ports;
pub mod settings;
pub mod synctex;
pub mod toolchain;
pub mod trust;
pub mod workspace;
