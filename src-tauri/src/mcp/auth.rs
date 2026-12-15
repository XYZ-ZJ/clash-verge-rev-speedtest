use warp::http::{HeaderMap, StatusCode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPolicy {
    pub port: u16,
    pub auth_mode: String,
    pub token: Option<String>,
}

pub enum AuthRejection {
    Forbidden(&'static str),
    UnsupportedMediaType(&'static str),
    Unauthorized(&'static str),
}

impl AuthRejection {
    pub const fn status_code(&self) -> StatusCode {
        match self {
            Self::Forbidden(_) => StatusCode::FORBIDDEN,
            Self::UnsupportedMediaType(_) => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Self::Unauthorized(_) => StatusCode::UNAUTHORIZED,
        }
    }

    pub const fn message(&self) -> &'static str {
        match self {
            Self::Forbidden(m) | Self::UnsupportedMediaType(m) | Self::Unauthorized(m) => m,
        }
    }
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn validate_request(headers: &HeaderMap, policy: &AuthPolicy, require_json_ct: bool) -> Result<(), AuthRejection> {
    if headers.contains_key("origin") || headers.contains_key("referer") {
        return Err(AuthRejection::Forbidden(
            "browser Origin/Referer headers are forbidden on MCP endpoint",
        ));
    }

    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or_default();
    let expected_ip = format!("127.0.0.1:{}", policy.port);
    let expected_localhost = format!("localhost:{}", policy.port);
    if !host.eq_ignore_ascii_case(&expected_ip) && !host.eq_ignore_ascii_case(&expected_localhost) {
        return Err(AuthRejection::Forbidden("invalid Host header for local MCP endpoint"));
    }

    if require_json_ct {
        let ct = headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .unwrap_or_default();
        let media_type = ct.split(';').next().map(str::trim).unwrap_or_default();
        if !media_type.eq_ignore_ascii_case("application/json") {
            return Err(AuthRejection::UnsupportedMediaType(
                "Content-Type must be application/json",
            ));
        }
    }

    // Fail closed: any auth mode other than "none" requires a Bearer token.
    if policy.auth_mode != "none" {
        let Some(expected) = policy.token.as_deref() else {
            return Err(AuthRejection::Unauthorized("MCP token is not initialized"));
        };
        let provided = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
            .map(str::trim)
            .unwrap_or_default();
        if !constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
            return Err(AuthRejection::Unauthorized("invalid or missing Bearer token"));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use warp::http::HeaderValue;

    fn base_policy(auth_mode: &str, token: Option<&str>) -> AuthPolicy {
        AuthPolicy {
            port: 28890,
            auth_mode: auth_mode.to_owned(),
            token: token.map(str::to_owned),
        }
    }

    fn valid_headers() -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("host", HeaderValue::from_static("127.0.0.1:28890"));
        h.insert("content-type", HeaderValue::from_static("application/json"));
        h
    }

    #[test]
    fn rejects_origin_referer_invalid_host_and_non_json() {
        let policy = base_policy("none", None);
        assert!(validate_request(&valid_headers(), &policy, true).is_ok());

        let mut with_origin = valid_headers();
        with_origin.insert("origin", HeaderValue::from_static("https://evil.example"));
        assert!(matches!(
            validate_request(&with_origin, &policy, true),
            Err(AuthRejection::Forbidden(_))
        ));

        let mut with_referer = valid_headers();
        with_referer.insert("referer", HeaderValue::from_static("https://evil.example/"));
        assert!(matches!(
            validate_request(&with_referer, &policy, true),
            Err(AuthRejection::Forbidden(_))
        ));

        let mut bad_host = valid_headers();
        bad_host.insert("host", HeaderValue::from_static("evil.example:28890"));
        assert!(matches!(
            validate_request(&bad_host, &policy, true),
            Err(AuthRejection::Forbidden(_))
        ));

        let mut bad_ct = valid_headers();
        bad_ct.insert("content-type", HeaderValue::from_static("text/plain"));
        assert!(matches!(
            validate_request(&bad_ct, &policy, true),
            Err(AuthRejection::UnsupportedMediaType(_))
        ));
    }

    #[test]
    fn enforces_bearer_token_in_token_mode() {
        let policy = base_policy("token", Some("cv_mcp_secret123"));
        assert!(matches!(
            validate_request(&valid_headers(), &policy, true),
            Err(AuthRejection::Unauthorized(_))
        ));

        let mut wrong = valid_headers();
        wrong.insert("authorization", HeaderValue::from_static("Bearer wrong"));
        assert!(matches!(
            validate_request(&wrong, &policy, true),
            Err(AuthRejection::Unauthorized(_))
        ));

        let mut ok = valid_headers();
        ok.insert("authorization", HeaderValue::from_static("Bearer cv_mcp_secret123"));
        assert!(validate_request(&ok, &policy, true).is_ok());
    }

    #[test]
    fn unknown_auth_mode_fails_closed_to_token_mode() {
        let policy = base_policy("weird-mode", Some("cv_mcp_secret123"));
        // Without a Bearer token, unknown modes must be rejected (401).
        assert!(matches!(
            validate_request(&valid_headers(), &policy, true),
            Err(AuthRejection::Unauthorized(_))
        ));
        // With a valid Bearer token, requests succeed.
        let mut ok = valid_headers();
        ok.insert("authorization", HeaderValue::from_static("Bearer cv_mcp_secret123"));
        assert!(validate_request(&ok, &policy, true).is_ok());
    }
}
