use serde_yaml_ng::Value;

const REDACTED: &str = "***";

/// Secret-bearing keys inside `proxies` sequence entries.
const PROXY_SECRET_KEYS: &[&str] = &["password", "uuid", "token", "psk", "private-key", "secret", "auth"];

/// Secret-bearing keys inside `listeners` entries (applied recursively).
const LISTENER_SECRET_KEYS: &[&str] = &["authentication", "users", "password", "token", "secret"];

/// Secret-bearing keys inside a `plugin-opts` mapping.
const PLUGIN_OPTS_SECRET_KEYS: &[&str] = &["password", "token", "secret", "psk", "private-key", "auth"];

/// Redact secrets from profile/runtime configuration content.
///
/// Parses YAML or JSON (serde_yaml_ng accepts both) and redacts:
/// - top-level `secret` and `external-controller-secret`
/// - top-level `authentication` (every entry masked)
/// - top-level `listeners` credentials (`authentication`/`users`/`password`/
///   `token`/`secret`, recursively)
/// - `password`/`uuid`/`token`/`psk`/`private-key`/`secret`/`auth` inside `proxies`
/// - `plugin-opts` nested secrets and WireGuard `pre-shared-key`
/// - `url` query strings, userinfo, and fragments inside `proxy-providers`
/// - any `url` field with query-string tokens
///
/// If parsing fails, falls back to line-based redaction so secrets are
/// never leaked raw.
pub fn redact_profile_content(content: &str) -> String {
    match serde_yaml_ng::from_str::<Value>(content) {
        Ok(mut value) => {
            redact_yaml_value(&mut value);
            serde_yaml_ng::to_string(&value).unwrap_or_else(|_| fallback_line_redaction(content))
        }
        Err(_) => fallback_line_redaction(content),
    }
}

/// Mask every listed key present in `map` with the redaction marker.
fn redact_secret_keys(map: &mut serde_yaml_ng::Mapping, keys: &[&str]) {
    for key in keys {
        let k = Value::String((*key).to_owned());
        if map.contains_key(&k) {
            map.insert(k, Value::String(REDACTED.to_owned()));
        }
    }
}

fn redact_yaml_value(value: &mut Value) {
    match value {
        Value::Mapping(map) => {
            redact_secret_keys(map, &["secret", "external-controller-secret"]);
            // Top-level `authentication` may be a mapping or a sequence;
            // mask every entry regardless of shape.
            let authentication = Value::String("authentication".to_owned());
            if let Some(auth) = map.get_mut(&authentication) {
                redact_authentication(auth);
            }
            let proxies = Value::String("proxies".to_owned());
            if let Some(Value::Sequence(items)) = map.get_mut(&proxies) {
                for item in items.iter_mut() {
                    if let Value::Mapping(proxy) = item {
                        redact_secret_keys(proxy, PROXY_SECRET_KEYS);
                    }
                }
            }
            // Top-level `listeners` entries may be a sequence or a mapping;
            // redact their credentials recursively.
            let listeners = Value::String("listeners".to_owned());
            if let Some(listeners) = map.get_mut(&listeners) {
                redact_listeners(listeners);
            }
            let providers = Value::String("proxy-providers".to_owned());
            if let Some(Value::Mapping(providers_map)) = map.get_mut(&providers) {
                for provider in providers_map.values_mut() {
                    if let Value::Mapping(p) = provider {
                        redact_url_field(p);
                        redact_secret_keys(p, &["token", "secret", "password"]);
                    }
                }
            }
            for v in map.values_mut() {
                redact_nested(v);
            }
        }
        Value::Sequence(items) => {
            for item in items.iter_mut() {
                redact_nested(item);
            }
        }
        _ => {}
    }
}

/// Mask every entry of an `authentication` block (mapping or sequence).
fn redact_authentication(value: &mut Value) {
    match value {
        Value::Mapping(map) => {
            for v in map.values_mut() {
                *v = Value::String(REDACTED.to_owned());
            }
        }
        Value::Sequence(items) => {
            for item in items.iter_mut() {
                *item = Value::String(REDACTED.to_owned());
            }
        }
        _ => *value = Value::String(REDACTED.to_owned()),
    }
}

/// Redact credentials inside top-level `listeners` entries, which may be
/// expressed as a sequence of mappings or a mapping of listener names.
fn redact_listeners(value: &mut Value) {
    match value {
        Value::Sequence(items) => {
            for item in items.iter_mut() {
                if let Value::Mapping(listener) = item {
                    redact_secret_keys(listener, LISTENER_SECRET_KEYS);
                }
                redact_nested(item);
            }
        }
        Value::Mapping(map) => {
            for item in map.values_mut() {
                if let Value::Mapping(listener) = item {
                    redact_secret_keys(listener, LISTENER_SECRET_KEYS);
                }
                redact_nested(item);
            }
        }
        _ => {}
    }
}

fn redact_nested(value: &mut Value) {
    match value {
        Value::Mapping(map) => {
            redact_url_field(map);
            redact_secret_keys(map, PROXY_SECRET_KEYS);
            // WireGuard pre-shared keys (e.g. `proxies[*].pre-shared-key`
            // and `proxies[*].peers[*].pre-shared-key`).
            let pre_shared_key = Value::String("pre-shared-key".to_owned());
            if map.contains_key(&pre_shared_key) {
                map.insert(pre_shared_key, Value::String(REDACTED.to_owned()));
            }
            // `plugin-opts` nested secrets (e.g. `plugin-opts.password`).
            let plugin_opts = Value::String("plugin-opts".to_owned());
            if let Some(Value::Mapping(opts)) = map.get_mut(&plugin_opts) {
                redact_secret_keys(opts, PLUGIN_OPTS_SECRET_KEYS);
            }
            for v in map.values_mut() {
                redact_nested(v);
            }
        }
        Value::Sequence(items) => {
            for item in items.iter_mut() {
                redact_nested(item);
            }
        }
        _ => {}
    }
}

fn redact_url_field(map: &mut serde_yaml_ng::Mapping) {
    let url_key = Value::String("url".to_owned());
    if let Some(Value::String(url)) = map.get(&url_key).cloned() {
        map.insert(url_key, Value::String(redact_url(&url)));
    }
}

/// Redact a URL: strip userinfo, redact all query values, and drop the fragment.
pub fn redact_url(url: &str) -> String {
    let (base, fragment) = match url.split_once('#') {
        Some((b, _)) => (b.to_owned(), format!("#{REDACTED}")),
        None => (url.to_owned(), String::new()),
    };
    let (scheme, rest) = match base.find("://") {
        Some(i) => (&base[..i + 3], &base[i + 3..]),
        None => ("", base.as_str()),
    };
    let (authority, query) = match rest.split_once('?') {
        Some((a, q)) => (a.to_owned(), Some(q.to_owned())),
        None => (rest.to_owned(), None),
    };
    let authority = match authority.rfind('@') {
        Some(at) => format!("{REDACTED}@{}", &authority[at + 1..]),
        None => authority,
    };
    let mut out = format!("{scheme}{authority}");
    if let Some(q) = query {
        let redacted_query: Vec<String> = q
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some((k, _)) => format!("{k}={REDACTED}"),
                None => REDACTED.to_owned(),
            })
            .collect();
        out.push('?');
        out.push_str(&redacted_query.join("&"));
    }
    out.push_str(&fragment);
    out
}

/// Keys masked when a fallback line starts with `<key>:`.
const FALLBACK_LINE_KEYS: &[&str] = &[
    "password",
    "uuid",
    "secret",
    "token",
    "external-controller-secret",
    "authentication",
    "pre-shared-key",
    "psk",
    "private-key",
];

/// Context keywords whose lines get inline `key: value` secret masking.
const FALLBACK_INLINE_CONTEXTS: &[&str] = &["authentication", "pre-shared-key", "plugin-opts"];

/// Inline secret keys masked inside `authentication`/`pre-shared-key`/
/// `plugin-opts` lines that do not parse as YAML/JSON.
const FALLBACK_INLINE_KEYS: &[&str] = &["password", "psk", "token", "secret", "private-key"];

/// Mask inline `key: value` / `key=value` secrets on a single fallback line
/// when the line mentions `authentication`, `pre-shared-key`, or `plugin-opts`.
fn redact_inline_secrets(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    if !FALLBACK_INLINE_CONTEXTS.iter().any(|context| lower.contains(context)) {
        return line.to_owned();
    }
    let mut out: Vec<String> = Vec::new();
    let mut mask_next = false;
    for token in line.split_whitespace() {
        if mask_next {
            // The previous token was a secret key without an inline value;
            // mask this value token instead.
            out.push(format!("\"{REDACTED}\""));
            mask_next = false;
            continue;
        }
        let lower_token = token.to_ascii_lowercase();
        let Some(sep) = lower_token.find([':', '=']) else {
            out.push(token.to_owned());
            continue;
        };
        let key = lower_token[..sep]
            .trim()
            .trim_start_matches(['{', '[', '"', '\''])
            .trim_end_matches(['"', '\'']);
        if !FALLBACK_INLINE_KEYS.contains(&key) {
            out.push(token.to_owned());
            continue;
        }
        let value = token[sep..].trim_start_matches([':', '=']).trim();
        if value.is_empty() {
            out.push(format!("{key}:"));
            mask_next = true;
        } else {
            out.push(format!("{key}: \"{REDACTED}\""));
        }
    }
    out.join(" ")
}

/// Fallback redaction for content that does not parse as YAML/JSON.
fn fallback_line_redaction(content: &str) -> String {
    content
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            let lower = trimmed.to_ascii_lowercase();
            if FALLBACK_LINE_KEYS
                .iter()
                .any(|key| lower.starts_with(&format!("{key}:")))
            {
                let indent = &line[..line.len() - trimmed.len()];
                let key = trimmed.split(':').next().unwrap_or_default();
                format!("{indent}{key}: \"{REDACTED}\"")
            } else if lower.contains("://") {
                line.split_whitespace()
                    .map(|token| {
                        if token.starts_with("http://") || token.starts_with("https://") {
                            redact_url(token)
                        } else {
                            token.to_owned()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                redact_inline_secrets(line)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_yaml_profile_secrets() {
        let input = r"
mixed-port: 7897
secret: my-controller-secret
external-controller-secret: my-external-secret
proxies:
  - name: ss-node
    type: ss
    password: super-secret-password
    uuid: 12345678-1234-1234-1234-123456789abc
  - name: vmess-node
    type: vmess
    uuid: abcdefgh-1234-5678-9abc-defg hijklmnop
    token: vmess-token-value
proxy-providers:
  provider-a:
    type: http
    url: https://sub.example.com/sub?token=abc123&foo=bar
    token: provider-token
";
        let out = redact_profile_content(input);
        assert!(out.contains(REDACTED), "expected redaction marker: {out}");
        for secret in [
            "my-controller-secret",
            "my-external-secret",
            "super-secret-password",
            "12345678-1234-1234-1234-123456789abc",
            "vmess-token-value",
            "abc123",
            "provider-token",
        ] {
            assert!(!out.contains(secret), "secret '{secret}' leaked: {out}");
        }
        assert!(out.contains("sub.example.com"), "host should survive: {out}");
        assert!(out.contains("token="), "query key should survive: {out}");
    }

    #[test]
    fn redacts_json_profile_secrets() {
        let input = r#"{
  "secret": "json-controller-secret",
  "external-controller-secret": "json-external-secret",
  "proxies": [
    { "name": "n1", "type": "ss", "password": "json-password", "uuid": "json-uuid-value" }
  ],
  "proxy-providers": {
    "p1": {
      "type": "http",
      "url": "https://sub.example.org/sub?key=secretkey#frag",
      "password": "provider-password"
    }
  }
}"#;
        let out = redact_profile_content(input);
        assert!(out.contains(REDACTED), "expected redaction marker: {out}");
        for secret in [
            "json-controller-secret",
            "json-external-secret",
            "json-password",
            "json-uuid-value",
            "secretkey",
            "provider-password",
            "frag",
        ] {
            assert!(!out.contains(secret), "secret '{secret}' leaked: {out}");
        }
    }

    #[test]
    fn fallback_redaction_for_unparsable_content() {
        let input = "not: [valid yaml\n  password: raw-password\n  url: https://example.com/sub?token=abc#x";
        let out = redact_profile_content(input);
        assert!(!out.contains("raw-password"), "secret leaked: {out}");
        assert!(!out.contains("token=abc"), "secret leaked: {out}");
    }

    #[test]
    fn redact_url_strips_userinfo_query_and_fragment() {
        let out = redact_url("https://user:pass@sub.example.com/path?token=abc&x=1#section");
        assert_eq!(out, "https://***@sub.example.com/path?token=***&x=***#***");
    }

    #[test]
    fn redacts_top_level_authentication_block() {
        let input = r"
authentication:
  - type: http
    username: admin
    password: auth-block-password
mixed-port: 7890
";
        let out = redact_profile_content(input);
        assert!(!out.contains("auth-block-password"), "secret leaked: {out}");
        assert!(out.contains("mixed-port"), "non-secret keys should survive: {out}");
    }

    #[test]
    fn redacts_listener_credentials() {
        let input = r"
listeners:
  - name: https-in
    port: 7891
    authentication:
      users:
        - name: listener-user
          password: listener-password
    token: listener-token
  - name: redirect-in
    port: 7892
    secret: redirect-secret
";
        let out = redact_profile_content(input);
        for secret in [
            "listener-password",
            "listener-token",
            "redirect-secret",
            "listener-user",
        ] {
            assert!(!out.contains(secret), "secret '{secret}' leaked: {out}");
        }
        assert!(out.contains("7891"), "non-secret keys should survive: {out}");
    }

    #[test]
    fn redacts_plugin_opts_and_wireguard_pre_shared_key() {
        let input = r"
proxies:
  - name: ss-with-plugin
    type: ss
    plugin: obfs
    plugin-opts:
      mode: http
      password: plugin-password
      token: plugin-token
  - name: wg-node
    type: wireguard
    pre-shared-key: wg-global-psk
    peers:
      - public-key: peer-public-key
        pre-shared-key: peer-psk
";
        let out = redact_profile_content(input);
        for secret in ["plugin-password", "plugin-token", "wg-global-psk", "peer-psk"] {
            assert!(!out.contains(secret), "secret '{secret}' leaked: {out}");
        }
        assert!(out.contains("obfs"), "non-secret keys should survive: {out}");
        assert!(out.contains("peer-public-key"), "public key should survive: {out}");
    }

    #[test]
    fn fallback_redaction_masks_inline_secrets() {
        let input = "not: [valid yaml\n  authentication: {password: inline-auth-password}\n  plugin-opts: {psk: inline-plugin-psk, mode: obfs}\n  pre-shared-key: inline-wg-psk\n  url: https://example.com/sub?token=inline-token";
        let out = redact_profile_content(input);
        for secret in [
            "inline-auth-password",
            "inline-plugin-psk",
            "inline-wg-psk",
            "inline-token",
        ] {
            assert!(!out.contains(secret), "secret '{secret}' leaked: {out}");
        }
        assert!(out.contains("obfs"), "non-secret values should survive: {out}");
    }
}
