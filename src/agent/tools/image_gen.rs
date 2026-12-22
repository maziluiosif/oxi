//! `generate_image`: run [`crate::image_gen::generate_image`] for the agent and hand back a
//! Markdown image link the answer can embed.

use std::path::Path;

use serde_json::Value;

use super::ToolEnv;
use super::paths::{err, resolve_under_cwd_for_create};

/// Parsed tool arguments.
fn request_from_args(
    cwd: &Path,
    args: &Value,
) -> Result<crate::image_gen::ImageGenRequest, String> {
    let prompt = args
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| err("missing prompt"))?
        .to_string();
    let output_path = match args
        .get("output_path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(p) => {
            let abs = resolve_under_cwd_for_create(cwd, p)?;
            if abs.is_dir() {
                return Err(err(
                    "output_path is a directory; give a file name ending in .png",
                ));
            }
            Some(abs)
        }
        None => None,
    };
    let as_u64 = |key: &str| {
        args.get(key).and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
    };
    Ok(crate::image_gen::ImageGenRequest {
        prompt,
        model: None,
        size: args
            .get("size")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        steps: as_u64("steps").map(|n| n.min(u32::MAX as u64) as u32),
        seed: as_u64("seed"),
        output_path,
    })
}

/// The tool's text result: where the image is, how it was made, and the Markdown to embed.
fn format_output(cwd: &Path, prompt: &str, out: &crate::image_gen::ImageGenOutput) -> String {
    let rel = crate::image_gen::display_path(&out.path, Some(cwd));
    let mut text = format!(
        "Generated image saved to {rel}\n\
         Absolute path: {}\n\
         Model: {} \u{00b7} Size: {} \u{00b7} Time: {}s \u{00b7} {} KB\n",
        out.path.display(),
        out.model,
        out.size,
        out.elapsed_secs(),
        out.bytes_len.div_ceil(1024),
    );
    if let Some(revised) = &out.revised_prompt
        && revised.trim() != prompt.trim()
    {
        text.push_str(&format!("Revised prompt: {revised}\n"));
    }
    text.push_str(&format!(
        "\nInclude this Markdown in your answer so the user sees the image:\n{}",
        out.markdown_image(prompt)
    ));
    text
}

pub(crate) fn tool_generate_image(
    cwd: &Path,
    args: &Value,
    env: &ToolEnv,
) -> Result<String, String> {
    let Some(ctx) = env.image_gen.clone() else {
        return Err(
            "Image generation is not available here: turn it on in Settings → Image generation."
                .to_string(),
        );
    };
    let mut req = request_from_args(cwd, args)?;
    // Pick the path now so the undo journal can record it before the file appears.
    let path = req
        .output_path
        .clone()
        .unwrap_or_else(|| crate::image_gen::default_output_path(Some(cwd), &req.prompt, "png"));
    req.output_path = Some(path.clone());
    if let Some(journal) = &env.undo_journal {
        journal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_before(&path)?;
    }
    let result = crate::runtime::block_in_place(|| {
        crate::runtime::block_on(crate::image_gen::generate_image(&ctx, &req, Some(cwd)))
    })??;
    if let Some(journal) = &env.undo_journal {
        journal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_after(&result.path)?;
    }
    Ok(format_output(cwd, &req.prompt, &result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn workspace() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "oxi-tool-image-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn parses_arguments() {
        let ws = workspace();
        let req = request_from_args(
            &ws,
            &json!({"prompt": " a fox ", "size": "768x768", "steps": "8", "seed": 42,
                    "output_path": "art/fox.png"}),
        )
        .unwrap();
        assert_eq!(req.prompt, "a fox");
        assert_eq!(req.size.as_deref(), Some("768x768"));
        assert_eq!(req.steps, Some(8));
        assert_eq!(req.seed, Some(42));
        assert_eq!(req.output_path, Some(ws.join("art/fox.png")));
        assert!(request_from_args(&ws, &json!({"prompt": "  "})).is_err());
        assert!(request_from_args(&ws, &json!({})).is_err());
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn output_path_must_stay_in_workspace() {
        let ws = workspace();
        let e = request_from_args(&ws, &json!({"prompt": "x", "output_path": "../escape.png"}))
            .unwrap_err();
        assert!(e.contains("escapes"), "{e}");
        let e = request_from_args(&ws, &json!({"prompt": "x", "output_path": "."})).unwrap_err();
        assert!(e.contains("directory"), "{e}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn output_mentions_markdown_and_paths() {
        let ws = workspace();
        let path = ws.join(".oxi/generated-images/img-1-fox.png");
        let out = crate::image_gen::ImageGenOutput {
            file_uri: crate::image_gen::file_uri(&path),
            path,
            model: "flux2-klein-4b".into(),
            size: "1024x1024".into(),
            elapsed_ms: 12_300,
            revised_prompt: Some("a cute fox".into()),
            bytes_len: 2048,
        };
        let text = format_output(&ws, "a fox", &out);
        assert!(
            text.contains(
                "saved to .oxi/generated-images/img-1-fox.png"
                    .replace('/', std::path::MAIN_SEPARATOR_STR)
                    .as_str()
            )
        );
        assert!(text.contains("12.3s"));
        assert!(text.contains("2 KB"));
        assert!(text.contains("Revised prompt: a cute fox"));
        assert!(text.contains(&format!("![a fox]({})", out.file_uri)));
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn unavailable_without_context() {
        let env = ToolEnv {
            evidence: None,
            enabled: vec![true; crate::settings::ALL_TOOL_NAMES.len()],
            web_search_url: String::new(),
            web_search_backend: Default::default(),
            bash_timeout_cap_secs: 10,
            mcp: None,
            subagent: None,
            undo_journal: None,
            delegation: None,
            image_gen: None,
            browser_chat: None,
        };
        let e = tool_generate_image(Path::new("."), &json!({"prompt": "x"}), &env).unwrap_err();
        assert!(e.contains("Settings"));
    }
}
