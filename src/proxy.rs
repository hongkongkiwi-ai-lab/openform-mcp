use std::time::Duration;

use reqwest::Client;
use url::Url;

pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Precedence order for outbound proxy environment variables (matched case-insensitively).
pub const PROXY_ENV_PRECEDENCE: &[&str] = &[
    "MCP_PROXY",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "ALL_PROXY",
    "SOCKS_PROXY",
    "UPSTREAM_PROXY_URL",
];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResolvedProxyConfig {
    pub proxy_url: Option<String>,
    pub no_proxy: Option<String>,
    pub insecure_tls: bool,
    pub warnings: Vec<String>,
}

/// Returns `true` if `val` is a sentinel requesting a direct connection
/// (`"direct"` or `"none"`, case-insensitive), bypassing all proxy env vars.
pub fn is_direct_proxy(val: &str) -> bool {
    matches!(val.trim().to_ascii_lowercase().as_str(), "direct" | "none")
}

/// Redacts embedded username/password credentials from a proxy URL for safe logging.
pub fn redact_proxy_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if trimmed.contains("://") {
        if let Ok(mut parsed) = Url::parse(trimmed) {
            let has_user = !parsed.username().is_empty();
            let has_pass = parsed.password().is_some();
            if has_user || has_pass {
                if has_user {
                    let _ = parsed.set_username("***");
                }
                if has_pass {
                    let _ = parsed.set_password(Some("***"));
                }
                return parsed.to_string();
            }
            return trimmed.to_string();
        }
    }

    // Fallback for schemeless or partially malformed URLs containing userinfo before `@`.
    if let Some((prefix, rest)) = trimmed.split_once("://") {
        if let Some((userinfo, host_part)) = rest.rsplit_once('@') {
            let redacted_userinfo = if userinfo.contains(':') {
                "***:***"
            } else {
                "***"
            };
            return format!("{prefix}://{redacted_userinfo}@{host_part}");
        }
    } else if let Some((userinfo, host_part)) = trimmed.rsplit_once('@') {
        let redacted_userinfo = if userinfo.contains(':') {
            "***:***"
        } else {
            "***"
        };
        return format!("{redacted_userinfo}@{host_part}");
    }

    trimmed.to_string()
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Resolves effective outbound proxy and no-proxy settings from CLI flags and environment variables.
///
/// CLI flags `--proxy` and `--no-proxy` take precedence over environment variables.
/// When both a CLI flag and one or more corresponding environment variables are set,
/// a credential-redacted warning is recorded in `ResolvedProxyConfig::warnings`.
pub fn resolve_proxy_config<I, K, V>(
    cli_proxy: Option<&str>,
    cli_no_proxy: Option<&str>,
    env_vars: I,
) -> ResolvedProxyConfig
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    let mut env_entries: Vec<(String, String)> = Vec::new();
    for (k, v) in env_vars {
        let val = v.as_ref().trim();
        if !val.is_empty() {
            env_entries.push((k.as_ref().to_string(), val.to_string()));
        }
    }

    // Collect matching proxy env vars in precedence order.
    let mut matched_proxy_envs: Vec<(String, String)> = Vec::new();
    for canonical in PROXY_ENV_PRECEDENCE {
        for (k, v) in &env_entries {
            if k.eq_ignore_ascii_case(canonical) {
                matched_proxy_envs.push((k.clone(), v.clone()));
            }
        }
    }

    // Collect matching NO_PROXY env vars (case-insensitive).
    let mut matched_no_proxy_envs: Vec<(String, String)> = Vec::new();
    for (k, v) in &env_entries {
        if k.eq_ignore_ascii_case("NO_PROXY") {
            matched_no_proxy_envs.push((k.clone(), v.clone()));
        }
    }

    let insecure_tls = env_entries
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("MCP_PROXY_INSECURE"))
        .map(|(_, v)| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);

    let mut warnings = Vec::new();

    let proxy_url = if let Some(cli_val) = non_empty(cli_proxy) {
        if !matched_proxy_envs.is_empty() {
            let env_summary = matched_proxy_envs
                .iter()
                .map(|(k, v)| format!("{k}={}", redact_proxy_url(v)))
                .collect::<Vec<_>>()
                .join(", ");
            warnings.push(format!(
                "Warning: CLI --proxy ({}) overrides environment proxy variable(s): {}",
                redact_proxy_url(&cli_val),
                env_summary
            ));
        }
        if is_direct_proxy(&cli_val) {
            None
        } else {
            Some(cli_val)
        }
    } else {
        matched_proxy_envs.first().and_then(|(_, v)| {
            if is_direct_proxy(v) {
                None
            } else {
                Some(v.clone())
            }
        })
    };

    let no_proxy = if let Some(cli_val) = non_empty(cli_no_proxy) {
        if !matched_no_proxy_envs.is_empty() {
            let env_summary = matched_no_proxy_envs
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(", ");
            warnings.push(format!(
                "Warning: CLI --no-proxy ({cli_val}) overrides environment variable(s): {env_summary}"
            ));
        }
        Some(cli_val)
    } else {
        matched_no_proxy_envs.first().map(|(_, v)| v.clone())
    };

    ResolvedProxyConfig {
        proxy_url,
        no_proxy,
        insecure_tls,
        warnings,
    }
}

/// Resolves proxy configuration from the current process environment.
pub fn resolve_proxy_from_process_env(
    cli_proxy: Option<&str>,
    cli_no_proxy: Option<&str>,
) -> ResolvedProxyConfig {
    resolve_proxy_config(cli_proxy, cli_no_proxy, std::env::vars())
}

/// Builds a `reqwest::Client` configured according to `ResolvedProxyConfig`.
///
/// Always disables reqwest's implicit environment-variable proxy lookup so that
/// `ResolvedProxyConfig` (with CLI overrides, `MCP_PROXY`, and `SOCKS_PROXY`) is authoritative.
pub fn build_http_client_with_proxy(config: &ResolvedProxyConfig) -> Result<Client, String> {
    let mut builder = Client::builder()
        .user_agent(concat!("openform-mcp/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .no_proxy();

    if let Some(proxy_url) = config
        .proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !is_direct_proxy(s))
    {
        let mut proxy = reqwest::Proxy::all(proxy_url)
            .map_err(|e| format!("Invalid proxy URL '{}': {e}", redact_proxy_url(proxy_url)))?;
        if let Some(no_proxy) = config
            .no_proxy
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            proxy = proxy.no_proxy(reqwest::NoProxy::from_string(no_proxy));
        }
        builder = builder.proxy(proxy);
    }

    if config.insecure_tls {
        eprintln!(
            "openform-mcp WARNING: MCP_PROXY_INSECURE is enabled - TLS certificate verification is disabled."
        );
        builder = builder.danger_accept_invalid_certs(true);
    }

    builder
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))
}
