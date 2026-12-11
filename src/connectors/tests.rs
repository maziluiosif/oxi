use std::collections::BTreeMap;

use super::*;

fn bundled(name: &str) -> &'static Server {
    &featured_by_name(name)
        .unwrap_or_else(|| panic!("{name} is not in the bundled list"))
        .server
}

fn answers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn named_server(name: &str) -> Server {
    Server {
        name: name.into(),
        ..Default::default()
    }
}

fn first_source(server: &Server) -> Source {
    server.install_options()[0].source
}

fn option_with_runtime(server: &Server, runtime: &str) -> InstallOption {
    server
        .install_options()
        .into_iter()
        .find(|o| o.runtime == Some(runtime))
        .unwrap_or_else(|| panic!("{} has no {runtime} option", server.name))
}

#[test]
fn bundled_list_is_usable() {
    let list = featured();
    assert!(list.len() >= 30, "only {} bundled connectors", list.len());
    let mut ids = Vec::new();
    for entry in list {
        assert!(
            CATEGORIES.contains(&entry.category.as_str()),
            "{}: unknown category {}",
            entry.server.name,
            entry.category
        );
        assert!(
            !entry.server.install_options().is_empty(),
            "{} has no way to install",
            entry.server.name
        );
        assert_eq!(sanitize_name(&entry.id), entry.id, "{}", entry.server.name);
        assert!(!ids.contains(&entry.id), "duplicate id {}", entry.id);
        ids.push(entry.id.clone());
    }
}

#[test]
fn a_hosted_connector_without_inputs_needs_nothing() {
    let notion = bundled("com.notion/mcp");
    let options = notion.install_options();
    // The SSE endpoint is left out: oxi speaks Streamable HTTP.
    assert_eq!(options.len(), 1);
    assert_eq!(options[0].label, "Hosted by mcp.notion.com");
    assert!(notion.fields(options[0].source).is_empty());
    let config = notion
        .build(
            options[0].source,
            &notion.suggested_name(),
            &BTreeMap::new(),
        )
        .unwrap();
    assert_eq!(config.name, "notion");
    assert_eq!(config.transport, McpTransport::Http);
    assert_eq!(config.url, "https://mcp.notion.com/mcp");
    assert_eq!(config.catalog_id, "com.notion/mcp");
    assert!(config.bearer_token.is_empty() && config.headers.is_empty());
}

#[test]
fn an_authorization_header_becomes_the_bearer_token() {
    let github = bundled("io.github.github/github-mcp-server");
    let remote = first_source(github);
    let fields = github.fields(remote);
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].label, "API key or token");
    assert!(fields[0].secret);
    let sample = format!("{}{}", "tok_", "abc");
    for typed in [
        sample.clone(),
        format!("Bearer {sample}"),
        format!("bearer  {sample}"),
    ] {
        let config = github
            .build(
                remote,
                "github",
                &answers(&[("header:Authorization", &typed)]),
            )
            .unwrap();
        assert_eq!(config.bearer_token, sample, "typed {typed:?}");
        assert!(config.headers.is_empty());
    }
}

#[test]
fn other_headers_are_kept_and_optional_switches_left_out() {
    let neon = bundled("com.neon/mcp");
    let remote = first_source(neon);
    let fields = neon.fields(remote);
    let switch = fields.iter().find(|f| f.label == "x-read-only").unwrap();
    assert!(switch.boolean);
    let off = neon.build(remote, "neon", &BTreeMap::new()).unwrap();
    assert!(off.headers.is_empty());
    let on = neon
        .build(remote, "neon", &answers(&[("header:x-read-only", "true")]))
        .unwrap();
    assert_eq!(on.headers, "x-read-only: true");
    assert!(on.needs_bridge());
}

#[test]
fn npm_packages_run_pinned_with_their_environment() {
    let brave = bundled("io.github.brave/brave-search-mcp-server");
    let option = &brave.install_options()[0];
    assert_eq!(option.runtime, Some("npx"));
    let missing = brave.build(option.source, "brave-search", &BTreeMap::new());
    assert_eq!(missing.unwrap_err(), "BRAVE_API_KEY is required.");
    let config = brave
        .build(
            option.source,
            "brave-search",
            &answers(&[("env:BRAVE_API_KEY", " key ")]),
        )
        .unwrap();
    assert_eq!(config.transport, McpTransport::Stdio);
    assert_eq!(config.command, "npx");
    assert_eq!(
        config.args,
        vec![
            "-y".to_string(),
            format!(
                "@brave/brave-search-mcp-server@{}",
                brave.packages[0].version
            )
        ]
    );
    assert_eq!(config.env, "BRAVE_API_KEY=key");
}

#[test]
fn repeated_positional_arguments_take_one_value_per_line() {
    let fs = bundled("io.github.modelcontextprotocol/server-filesystem");
    let option = &fs.install_options()[0];
    let fields = fs.fields(option.source);
    assert_eq!(fields.len(), 1);
    assert!(fields[0].repeated && fields[0].path && fields[0].required);
    let config = fs
        .build(
            option.source,
            "filesystem",
            &answers(&[(&fields[0].key, "/a\n\n /b c \n")]),
        )
        .unwrap();
    assert_eq!(&config.args[2..], ["/a", "/b c"]);
}

#[test]
fn docker_passes_environment_through_and_drops_empty_optional_templates() {
    let github = bundled("io.github.github/github-mcp-server");
    let docker = option_with_runtime(github, "docker");
    let fields = github.fields(docker.source);
    let token = fields
        .iter()
        .find(|f| f.variable.as_deref() == Some("token"))
        .unwrap();
    assert!(token.secret && !token.required);
    let without = github
        .build(docker.source, "github", &BTreeMap::new())
        .unwrap();
    assert_eq!(without.command, "docker");
    assert!(
        !without
            .args
            .iter()
            .any(|a| a.contains("GITHUB_PERSONAL_ACCESS_TOKEN"))
    );
    assert_eq!(
        without.args.last().unwrap(),
        &github.packages[0].identifier,
        "the tag in the identifier is kept as is"
    );
    let sample = format!("{}{}", "tok_", "x");
    let with = github
        .build(docker.source, "github", &answers(&[(&token.key, &sample)]))
        .unwrap();
    assert!(
        with.args
            .iter()
            .any(|a| a == &format!("GITHUB_PERSONAL_ACCESS_TOKEN={sample}"))
    );

    let grafana = bundled("io.github.grafana/mcp-grafana");
    let docker = option_with_runtime(grafana, "docker");
    let config = grafana
        .build(
            docker.source,
            "grafana",
            &answers(&[("env:GRAFANA_URL", "https://g.example.com")]),
        )
        .unwrap();
    assert_eq!(
        &config.args[..5],
        ["run", "-i", "--rm", "-e", "GRAFANA_URL"]
    );
    assert_eq!(config.env, "GRAFANA_URL=https://g.example.com");
}

#[test]
fn named_switches_are_just_their_flag_and_go_after_the_package() {
    let supabase = bundled("com.supabase/mcp");
    let npx = option_with_runtime(supabase, "npx");
    let config = supabase
        .build(
            npx.source,
            "supabase",
            &answers(&[
                ("env:SUPABASE_ACCESS_TOKEN", "sbp"),
                ("rarg:0", "abc"),
                ("rarg:1", "true"),
            ]),
        )
        .unwrap();
    assert_eq!(config.args[0], "-y");
    assert!(config.args[1].starts_with("@supabase/mcp-server-supabase@"));
    assert_eq!(&config.args[2..], ["--project-ref", "abc", "--read-only"]);
}

#[test]
fn several_endpoints_are_told_apart_by_path() {
    let linear = bundled("app.linear/linear");
    let labels: Vec<String> = linear
        .install_options()
        .into_iter()
        .map(|o| o.label)
        .collect();
    assert_eq!(
        labels,
        vec![
            "Hosted: mcp.linear.app/mcp",
            "Hosted: mcp.linear.app/mcp/readonly"
        ]
    );
}

#[test]
fn url_variables_are_filled_in() {
    let server: Server = serde_json::from_value(serde_json::json!({
        "name": "com.example/tenant",
        "remotes": [{
            "type": "streamable-http",
            "url": "https://{tenant}.example.com/mcp",
            "variables": { "tenant": { "description": "Your tenant" } }
        }]
    }))
    .unwrap();
    let source = server.install_options()[0].source;
    assert!(server.build(source, "t", &BTreeMap::new()).is_err());
    let config = server
        .build(source, "t", &answers(&[("url:tenant", "acme")]))
        .unwrap();
    assert_eq!(config.url, "https://acme.example.com/mcp");
}

#[test]
fn names_are_short_and_unique() {
    assert_eq!(named_server("com.example/mcp").suggested_name(), "example");
    assert_eq!(
        named_server("io.github.acme/acme-mcp-server").suggested_name(),
        "acme"
    );
    assert_eq!(
        named_server("io.github.acme/weather").suggested_name(),
        "weather"
    );
    assert_eq!(named_server("com.notion/mcp").suggested_name(), "notion");
    assert_eq!(sanitize_name(" My Tool.v2 "), "my-tool-v2");
    let taken = vec!["notion".to_string(), "notion-2".to_string()];
    assert_eq!(unique_name("notion", &taken), "notion-3");
    assert_eq!(unique_name("linear", &taken), "linear");
}

#[test]
fn publishers_come_from_the_verified_namespace() {
    assert_eq!(named_server("com.notion/mcp").publisher(), "notion.com");
    assert_eq!(
        named_server("io.github.getsentry/sentry-mcp").publisher(),
        "github.com/getsentry"
    );
}

#[test]
fn search_matches_every_word() {
    let notion = bundled("com.notion/mcp");
    assert!(matches(notion, "notion"));
    assert!(matches(notion, "NOTION workspace"));
    assert!(!matches(notion, "notion github"));
    assert!(matches(notion, "  "));
}

#[test]
fn google_and_bitwarden_connectors_build_cleanly() {
    let bitwarden = bundled(BITWARDEN_CATALOG_ID);
    let bw_opt = &bitwarden.install_options()[0];
    assert_eq!(bw_opt.runtime, Some("npx"));
    let bw_cfg = bitwarden
        .build(
            bw_opt.source,
            &bitwarden.suggested_name(),
            &answers(&[("env:BW_SESSION", "tok")]),
        )
        .unwrap();
    assert_eq!(bw_cfg.name, "bitwarden");
    assert_eq!(bw_cfg.command, "npx");
    assert_eq!(bw_cfg.args, vec!["-y", "@bitwarden/mcp-server@2026.7.0"]);
    assert_eq!(bw_cfg.env, "BW_SESSION=tok");

    let workspace = bundled("io.github.taylorwilsdon/workspace-mcp");
    assert!(matches(workspace, "gmail"));
    assert!(matches(workspace, "google drive"));
    let ws_fields = workspace.fields(first_source(workspace));
    assert!(
        ws_fields
            .iter()
            .any(|f| f.label == "GOOGLE_OAUTH_CLIENT_ID")
    );

    let gmail = bundled("io.github.mcp-z/mcp-gmail");
    let gmail_fields = gmail.fields(first_source(gmail));
    assert!(
        !gmail_fields.iter().any(|f| f.label == "-y"),
        "redundant -y runtime flag should be stripped"
    );

    let maps = bundled("com.googleapis.mapstools/mcp");
    let maps_source = first_source(maps);
    assert!(
        maps.build(maps_source, "google-maps", &BTreeMap::new())
            .is_err()
    );
    let maps_key = format!("{}{}", "test_", "maps_value");
    let maps_cfg = maps
        .build(
            maps_source,
            "google-maps",
            &answers(&[("header:X-Goog-Api-Key", &maps_key)]),
        )
        .unwrap();
    assert_eq!(maps_cfg.headers, format!("X-Goog-Api-Key: {maps_key}"));
}

#[test]
fn composio_gateway_covers_google_and_slack_in_one_click() {
    let composio = bundled(COMPOSIO_CATALOG_ID);
    assert_eq!(composio.connect_kind(), ConnectKind::BrowserSignIn);
    assert!(composio.is_one_click_hosted());
    let cfg = composio
        .build(
            first_source(composio),
            &composio.suggested_name(),
            &BTreeMap::new(),
        )
        .unwrap();
    assert_eq!(cfg.transport, McpTransport::Http);
    assert_eq!(cfg.url, "https://connect.composio.dev/mcp");
    assert!(cfg.bearer_token.is_empty() && cfg.headers.is_empty());

    let gw_meta = gateway_by_catalog_id(COMPOSIO_CATALOG_ID).expect("composio gateway metadata");
    assert_eq!(gw_meta.label, "Composio");
    assert_eq!(gw_meta.manage_url, "https://connect.composio.dev");
    assert_eq!(
        display_title_for(COMPOSIO_CATALOG_ID, "fallback"),
        "Composio"
    );
    assert_eq!(display_title_for("unknown/id", "fallback"), "fallback");

    for id in [
        "io.github.taylorwilsdon/workspace-mcp",
        "io.github.mcp-z/mcp-gmail",
        "io.github.piotr-agier/google-drive-mcp",
        "io.github.nspady/google-calendar-mcp",
        "dev.composio/slack",
    ] {
        let server = bundled(id);
        assert_eq!(server.connect_kind(), ConnectKind::ViaGateway, "{id}");
        let gw = gateway_for(id).unwrap_or_else(|| panic!("{id} missing gateway"));
        assert_eq!(gw.catalog_id, COMPOSIO_CATALOG_ID);
        assert_eq!(gw.label, "Composio");
        assert!(featured_by_name(&gw.catalog_id).is_some());
    }
}

#[test]
fn connect_kinds_and_humanized_labels_are_user_friendly() {
    for (name, expected) in [
        ("com.notion/mcp", ConnectKind::BrowserSignIn),
        ("com.zapier/mcp", ConnectKind::BrowserSignIn),
        (
            "io.github.brave/brave-search-mcp-server",
            ConnectKind::ApiKey,
        ),
        ("com.googleapis.mapstools/mcp", ConnectKind::ApiKey),
        (BITWARDEN_CATALOG_ID, ConnectKind::Local),
        (
            "io.github.modelcontextprotocol/server-filesystem",
            ConnectKind::Local,
        ),
    ] {
        assert_eq!(bundled(name).connect_kind(), expected, "{name}");
    }

    for (raw, expected) in [
        ("BRAVE_API_KEY", "Brave API key"),
        ("X-Goog-Api-Key", "Google API key"),
        ("BW_SESSION", "Bitwarden session key"),
        ("allowed directories", "Folders agents can access"),
        ("x-read-only", "X read only"),
    ] {
        assert_eq!(humanize_label(raw), expected, "{raw}");
    }
}

#[test]
fn bitwarden_status_and_login_error_parsing() {
    use super::bitwarden::{BitwardenStatus, classify_login_error, parse_status_json};

    assert_eq!(
        parse_status_json(r#"{"status":"unauthenticated","userEmail":null}"#),
        BitwardenStatus::SignedOut
    );
    assert_eq!(
        parse_status_json(
            r#"Warning: update available
{"status":"locked","userEmail":"ana@example.com"}"#
        ),
        BitwardenStatus::Ready {
            email: "ana@example.com".into(),
            unlocked: false,
        }
    );
    assert_eq!(
        parse_status_json(r#"{"status":"unlocked","userEmail":"ana@example.com"}"#),
        BitwardenStatus::Ready {
            email: "ana@example.com".into(),
            unlocked: true,
        }
    );
    assert!(matches!(
        parse_status_json("not json"),
        BitwardenStatus::Error(_)
    ));

    let two_fa = classify_login_error("? Two-step login method: Authenticator");
    assert!(two_fa.needs_two_step);
    let bad_pw = classify_login_error("Username or password is incorrect. Try again.");
    assert!(!bad_pw.needs_two_step);
    assert!(bad_pw.message.contains("incorrect"));
}
