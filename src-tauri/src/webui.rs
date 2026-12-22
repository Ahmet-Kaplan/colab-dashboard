//! Dependency-free browser Web UI (CDX-3b), served from the local API router at `/ui`.
//!
//! The API key is read from the URL fragment (`#key=...`) in the browser and is never sent to
//! the server as part of the page request. The page only calls same-origin router endpoints and
//! is protected by a strict CSP, `Referrer-Policy: no-referrer` and `Cache-Control: no-store`.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

pub const INDEX_HTML: &str = include_str!("../../ui/webui/index.html");

pub async fn ui_page() -> Response {
    let mut response = (StatusCode::OK, INDEX_HTML).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, max-age=0"),
    );
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    headers.insert(
        "content-security-policy",
        HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; \
             connect-src 'self'; img-src 'self' data: blob:; media-src 'self' data: blob:; \
             base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_uses_fragment_key_and_has_no_external_requests() {
        assert!(INDEX_HTML.contains("location.hash"));
        assert!(INDEX_HTML.contains("/openai/v1/chat/completions"));
        assert!(INDEX_HTML.contains("/openai/v1/images/generations"));
        assert!(INDEX_HTML.contains("/openai/v1/audio/speech"));
        // No external origins in markup or script.
        for needle in ["http://", "https://", "//cdn", "src=\"//", "fetch(\"http"] {
            assert!(
                !INDEX_HTML.contains(needle),
                "page must not reference external resource: {needle}"
            );
        }
        assert!(INDEX_HTML.contains("name=\"referrer\" content=\"no-referrer\""));
        // Key is only read from the fragment, not query parameters.
        assert!(INDEX_HTML.contains("#key="));
        assert!(!INDEX_HTML.contains("searchParams.get('key')"));
    }

    #[tokio::test]
    async fn handler_sets_security_headers() {
        let resp = ui_page().await;
        assert_eq!(resp.status(), StatusCode::OK);
        let headers = resp.headers();
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["x-frame-options"], "DENY");
        assert!(headers["cache-control"].to_str().unwrap().contains("no-store"));
        let csp = headers["content-security-policy"].to_str().unwrap();
        assert!(csp.contains("default-src 'none'"));
        assert!(csp.contains("connect-src 'self'"));
        assert!(!csp.contains("http://"));
        assert!(headers["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html"));
    }
}
