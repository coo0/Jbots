use reqwest::{Proxy, Url};
use std::{env, net::Ipv6Addr, process::Stdio, time::Duration};
use tokio::io::AsyncReadExt;

const SCHEMA: &str = "org.gnome.system.proxy";
const HTTPS_SCHEMA: &str = "org.gnome.system.proxy.https";
const SETTINGS_LIMIT: u64 = 16 * 1024;

fn env_first(upper: &str, lower: &str) -> Option<String> {
    env::var(upper).or_else(|_| env::var(lower)).ok()
}

pub(super) async fn gnome_https() -> Option<Proxy> {
    if [("HTTPS_PROXY", "https_proxy"), ("ALL_PROXY", "all_proxy")]
        .into_iter()
        .any(|(upper, lower)| env_first(upper, lower).is_some_and(|value| !value.is_empty()))
    {
        // Let reqwest handle explicit proxies, including their bypass rules and credentials.
        return None;
    }
    let no_proxy = env_first("NO_PROXY", "no_proxy").unwrap_or_default();
    if no_proxy.split(',').any(|rule| rule.trim() == "*") {
        return None;
    }
    let (proxy, ignored) = tokio::time::timeout(Duration::from_secs(1), async {
        if settings(&["get", SCHEMA, "mode"]).await?.trim() != "'manual'" {
            return None;
        }
        let proxy = endpoint(&settings(&["list-recursively", HTTPS_SCHEMA]).await?)?;
        let ignored = settings(&["get", SCHEMA, "ignore-hosts"]).await?;
        Some((proxy, ignored))
    })
    .await
    .ok()??;
    let ignored = ignore_hosts(&ignored)?;
    Some(Proxy::custom(move |url| {
        (url.scheme() == "https" && !bypasses(url, &no_proxy, &ignored)).then(|| proxy.clone())
    }))
}

async fn settings(args: &[&str]) -> Option<String> {
    // Use host GLib and schemas, not libraries or module paths injected by AppImage.
    // Keep only the desktop session variables needed to read the user's settings.
    let mut command = crate::process_manager::create_tokio_command("/usr/bin/gsettings");
    command.env_clear();
    for key in [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_CONFIG_DIRS",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "DCONF_PROFILE",
    ] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut output = Vec::new();
    child
        .stdout
        .take()?
        .take(SETTINGS_LIMIT + 1)
        .read_to_end(&mut output)
        .await
        .ok()?;
    if output.len() as u64 > SETTINGS_LIMIT || !child.wait().await.ok()?.success() {
        return None;
    }
    String::from_utf8(output).ok()
}

fn endpoint(settings: &str) -> Option<Url> {
    let value = |key| {
        settings.lines().find_map(|line| {
            let (name, value) = line
                .strip_prefix(HTTPS_SCHEMA)?
                .trim_start()
                .split_once(' ')?;
            (name == key).then(|| value.trim())
        })
    };
    let host = value("host")?.strip_prefix('\'')?.strip_suffix('\'')?;
    let port = value("port")?
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)?;
    if host.is_empty()
        || host
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "/@?#\\%\"'".contains(c))
    {
        return None;
    }
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{}]", host.parse::<Ipv6Addr>().ok()?)
    } else {
        host.to_owned()
    };
    // GNOME's HTTPS settings specify the HTTP CONNECT proxy for HTTPS destinations.
    let endpoint = Url::parse(&format!("http://{host}:{port}")).ok()?;
    (endpoint.host_str().is_some() && endpoint.port_or_known_default() == Some(port))
        .then_some(endpoint)
}

fn ignore_hosts(value: &str) -> Option<Vec<String>> {
    let value = value.trim();
    let entries = value.strip_prefix("@as ").unwrap_or(value);
    let entries = entries.strip_prefix('[')?.strip_suffix(']')?;
    if entries.trim().is_empty() {
        return Some(Vec::new());
    }
    entries
        .split(',')
        .map(|entry| {
            let entry = entry.trim().strip_prefix('\'')?.strip_suffix('\'')?;
            (!entry.contains(['\'', '\\'])).then(|| entry.to_ascii_lowercase())
        })
        .collect()
}

fn domain_matches(host: &str, rule: &str) -> bool {
    host == rule
        || (!rule.is_empty()
            && host
                .strip_suffix(rule)
                .is_some_and(|prefix| prefix.ends_with('.')))
}

fn bypasses(url: &Url, no_proxy: &str, ignored: &[String]) -> bool {
    // Updates and permitted redirects use DNS names, so IP ranges cannot match here.
    let Some(host) = url.host_str() else {
        return true;
    };
    no_proxy.split(',').any(|rule| {
        let rule = rule.trim().to_ascii_lowercase();
        rule == "*" || domain_matches(host, rule.strip_prefix('.').unwrap_or(&rule))
    }) || ignored.iter().any(|rule| {
        let rule = if let Some((host, port)) = rule.rsplit_once(':') {
            if port.parse::<u16>().ok() != url.port_or_known_default() {
                return false;
            }
            host
        } else {
            rule
        };
        if let Some(domain) = rule.strip_prefix("*.").or_else(|| rule.strip_prefix('.')) {
            domain_matches(host, domain)
        } else {
            rule == "*" || host == rule
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_settings_without_accepting_userinfo() {
        let settings =
            |host, port| format!("{HTTPS_SCHEMA} host '{host}'\n{HTTPS_SCHEMA} port {port}\n");
        let endpoint_ok = endpoint(&settings("proxy.example", 3128)).is_some();
        assert!(endpoint_ok);
        assert!(endpoint(&settings("user@proxy.example", 3128)).is_none());
        assert!(endpoint(&settings("proxy.example", 0)).is_none());
    }

    #[test]
    fn honors_both_bypass_lists_with_domain_boundaries() {
        let ignored = ignore_hosts("['github.com', '*.assets.example:443']").unwrap();
        let bypass = |host: &str, env: &str| {
            bypasses(
                &Url::parse(&format!("https://{host}")).unwrap(),
                env,
                &ignored,
            )
        };
        assert!(bypass("github.com", ""));
        assert!(!bypass("sub.github.com", ""));
        assert!(bypass("cdn.assets.example", ""));
        assert!(!bypass("cdn.assets.example:8443", ""));
        assert!(bypass(
            "raw.githubusercontent.com",
            ".githubusercontent.com"
        ));
        assert!(!bypass(
            "notgithubusercontent.com",
            ".githubusercontent.com"
        ));
        assert!(bypass("github.com", "*"));
        assert_eq!(ignore_hosts("@as []"), Some(Vec::new()));
    }
}
