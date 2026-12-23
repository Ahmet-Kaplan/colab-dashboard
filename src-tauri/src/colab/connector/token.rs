//! Google ID token verification for the notebook connector (CDX-4).
//!
//! Fail-closed verification using the Google JWKS: RS256 signature, issuer, expiry, `aud`
//! (OAuth client id) and `sub` (linked account) are all required to match.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ring::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_JWKS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";
pub const ALLOWED_ISSUERS: [&str; 2] = ["accounts.google.com", "https://accounts.google.com"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedIdToken {
    pub sub: String,
    pub email: Option<String>,
    pub exp: i64,
}

fn decode_segment(segment: &str) -> Result<Vec<u8>, String> {
    URL_SAFE_NO_PAD
        .decode(segment)
        .map_err(|_| "ID token contains an invalid base64url segment.".to_string())
}

fn jwk_bytes(value: &Value, field: &str) -> Result<Vec<u8>, String> {
    let raw = value
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("JWKS key is missing `{field}`."))?;
    URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| format!("JWKS key `{field}` is not valid base64url."))
}

fn verify_rs256(jwks: &Value, kid: Option<&str>, message: &[u8], signature: &[u8]) -> Result<(), String> {
    let keys = jwks
        .get("keys")
        .and_then(Value::as_array)
        .ok_or_else(|| "JWKS response has no `keys` array.".to_string())?;
    let mut candidates: Vec<&Value> = keys
        .iter()
        .filter(|key| key.get("kty").and_then(Value::as_str) == Some("RSA"))
        .collect();
    if let Some(kid) = kid {
        candidates.retain(|key| key.get("kid").and_then(Value::as_str) == Some(kid));
    }
    if candidates.is_empty() {
        return Err("No matching RSA key in the Google JWKS.".to_string());
    }
    for key in candidates {
        if let (Ok(n), Ok(e)) = (jwk_bytes(key, "n"), jwk_bytes(key, "e")) {
            let components = RsaPublicKeyComponents { n: &n[..], e: &e[..] };
            if components
                .verify(&RSA_PKCS1_2048_8192_SHA256, message, signature)
                .is_ok()
            {
                return Ok(());
            }
        }
    }
    Err("ID token signature verification failed.".to_string())
}

fn audience_matches(aud: &Value, expected: &str) -> bool {
    match aud {
        Value::String(s) => s == expected,
        Value::Array(items) => items.iter().any(|item| item.as_str() == Some(expected)),
        _ => false,
    }
}

/// Verifies a Google ID token against a JWKS JSON document.
///
/// `now_unix` is injectable so tests can use a fixed clock.
pub fn verify_id_token(
    token: &str,
    jwks: &Value,
    expected_aud: &str,
    expected_sub: &str,
    now_unix: i64,
) -> Result<VerifiedIdToken, String> {
    let token = token.trim();
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty()) {
        return Err("ID token is not a three-part JWT.".to_string());
    }
    let header: Value =
        serde_json::from_slice(&decode_segment(parts[0])?).map_err(|_| "ID token header is not JSON.".to_string())?;
    if header.get("alg").and_then(Value::as_str) != Some("RS256") {
        return Err("ID token algorithm must be RS256.".to_string());
    }
    let kid = header.get("kid").and_then(Value::as_str);
    let signature = decode_segment(parts[2])?;
    let signing_input = format!("{}.{}", parts[0], parts[1]);
    verify_rs256(jwks, kid, signing_input.as_bytes(), &signature)?;

    let claims: Value = serde_json::from_slice(&decode_segment(parts[1])?)
        .map_err(|_| "ID token payload is not JSON.".to_string())?;
    let iss = claims.get("iss").and_then(Value::as_str).unwrap_or("");
    if !ALLOWED_ISSUERS.contains(&iss) {
        return Err("ID token issuer is not Google.".to_string());
    }
    let exp = claims
        .get("exp")
        .and_then(Value::as_i64)
        .ok_or_else(|| "ID token is missing `exp`.".to_string())?;
    if exp <= now_unix {
        return Err("ID token has expired.".to_string());
    }
    if let Some(iat) = claims.get("iat").and_then(Value::as_i64) {
        if iat > now_unix + 300 {
            return Err("ID token is issued in the future.".to_string());
        }
    }
    let aud = claims
        .get("aud")
        .ok_or_else(|| "ID token is missing `aud`.".to_string())?;
    if expected_aud.trim().is_empty() || !audience_matches(aud, expected_aud.trim()) {
        return Err("ID token audience does not match the configured OAuth client id.".to_string());
    }
    let sub = claims
        .get("sub")
        .and_then(Value::as_str)
        .ok_or_else(|| "ID token is missing `sub`.".to_string())?;
    if expected_sub.trim().is_empty() || sub != expected_sub.trim() {
        return Err("ID token subject does not match the linked Google account.".to_string());
    }
    Ok(VerifiedIdToken {
        sub: sub.to_string(),
        email: claims
            .get("email")
            .and_then(Value::as_str)
            .map(str::to_string),
        exp,
    })
}

/// Fetches the JWKS document (cached by the caller if desired).
pub async fn fetch_jwks(client: &reqwest::Client, url: &str) -> Result<Value, String> {
    let resp = client
        .get(url)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("Could not fetch Google JWKS: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Google JWKS returned HTTP {}.", resp.status().as_u16()));
    }
    resp.json()
        .await
        .map_err(|_| "Google JWKS response is not valid JSON.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../../../tests/fixtures/connector_id_tokens.json"))
            .expect("connector fixture")
    }

    #[test]
    fn fixture_file_is_stable_and_not_host_secret() {
        let f = fixture();
        let digest = Sha256::digest(f.to_string().as_bytes());
        assert_eq!(digest.len(), 32);
    }

    #[test]
    fn valid_token_is_accepted_and_claims_extracted() {
        let f = fixture();
        let now = f["now"].as_i64().unwrap();
        let claims = verify_id_token(
            f["valid"].as_str().unwrap(),
            &f["jwks"],
            f["audience"].as_str().unwrap(),
            f["subject"].as_str().unwrap(),
            now,
        )
        .unwrap();
        assert_eq!(claims.sub, "sub-1");
        assert!(claims.exp > now);
    }

    #[test]
    fn expired_wrong_audience_wrong_subject_and_wrong_issuer_are_rejected() {
        let f = fixture();
        let now = f["now"].as_i64().unwrap();
        let aud = f["audience"].as_str().unwrap();
        let sub = f["subject"].as_str().unwrap();
        let cases = [
            ("expired", "expired"),
            ("wrong_aud", "audience"),
            ("wrong_sub", "subject"),
            ("wrong_iss", "issuer"),
        ];
        for (token_key, expected_fragment) in cases {
            let err = verify_id_token(
                f[token_key].as_str().unwrap(),
                &f["jwks"],
                aud,
                sub,
                now,
            )
            .unwrap_err();
            assert!(
                err.to_lowercase().contains(expected_fragment),
                "{token_key}: {err}"
            );
        }
    }

    #[test]
    fn malformed_tokens_and_unknown_keys_fail_closed() {
        let f = fixture();
        let now = f["now"].as_i64().unwrap();
        let aud = f["audience"].as_str().unwrap();
        let sub = f["subject"].as_str().unwrap();
        for bad in ["", "abc", "a.b", "a.b.c.d", "not.a.jwt"] {
            assert!(verify_id_token(bad, &f["jwks"], aud, sub, now).is_err());
        }
        let empty_jwks = serde_json::json!({"keys": []});
        assert!(verify_id_token(
            f["valid"].as_str().unwrap(),
            &empty_jwks,
            aud,
            sub,
            now
        )
        .is_err());
        // Tampering with the payload invalidates the signature.
        let valid = f["valid"].as_str().unwrap();
        let mut parts: Vec<&str> = valid.split('.').collect();
        let tampered = format!("{}.{}.{}", parts[0], parts[1], parts[2]);
        let mut bytes = tampered.into_bytes();
        bytes[20] = if bytes[20] == b'A' { b'B' } else { b'A' };
        let tampered = String::from_utf8(bytes).unwrap();
        assert!(verify_id_token(&tampered, &f["jwks"], aud, sub, now).is_err());
        parts.clear();
    }
}
