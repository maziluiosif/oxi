//! Settings page UI split by page and supporting subsystem.
//!
//! - [`layout`] owns page scaffolding, navigation, and save/discard flow.
//! - Page modules render one top-level settings destination each.
//! - Provider modules cover forms, SSH, OAuth, and background model discovery.
//! - Local HF modules cover the managed runtime UI, tasks, and message handling.

mod about_panel;
mod agent_panel;
mod appearance_panel;
pub(crate) mod connection_helpers;
pub(crate) mod connectors_panel;
mod dictation_panel;
mod editor_panel;
mod github_panel;
pub(crate) mod image_gen_panel;
mod layout;
mod local_hf_messages;
mod local_hf_panel;
mod local_hf_runtime;
mod orchestrator_panel;
mod permissions_panel;
mod prompts_panel;
mod provider_catalog;
pub(crate) mod provider_cli;
mod provider_connection;
pub(crate) mod provider_models;
mod provider_oauth;
mod provider_panel;
mod provider_ssh;
mod providers_panel;
mod router_panel;
mod search;
pub(crate) mod server_panel;
mod storage_panel;
mod terminal_panel;

pub(super) use provider_catalog::PROVIDER_GROUPS;
