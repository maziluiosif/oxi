//! Persistent settings (`~/.config/oxi/settings.json`).
//!
//! Split into `provider` (provider/profile domain types) and `app_settings` (the
//! top-level [`AppSettings`] struct, defaults, load/save/migration) and re-exported here,
//! so every existing `crate::settings::X` call site keeps working unchanged.

mod app_settings;
mod availability;
mod image_gen;
mod orchestrator;
mod oxi_tools;
pub mod patch;
mod provider;
pub mod registry;
mod router;

pub use app_settings::*;
pub use image_gen::*;
pub use orchestrator::*;
pub use oxi_tools::*;
pub use provider::*;
pub use router::*;
