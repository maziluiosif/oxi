//! OAuth login for OpenAI Codex and remote MCP servers (PKCE + localhost callback).

mod codex;
pub mod mcp;
mod store;

pub use codex::{ensure_codex_access_token, login_openai_codex, sign_in_openai_codex};
pub use store::{
    CodexOAuthRecord, OAuthStore, clear_codex, load_oauth_store, merge_codex, save_oauth_store,
};

/// Messages from background OAuth threads to the UI (drain each frame).
#[derive(Debug)]
pub enum OAuthUiMsg {
    CodexOpenBrowser {
        url: String,
    },
    CodexDone(Result<(), String>),
    /// A ChatGPT sign-in made in this app's browser for the remote server `host`; the UI hands
    /// the record to that server and never keeps it here.
    RemoteCodexSignIn {
        host: String,
        result: Result<CodexOAuthRecord, String>,
    },
}
