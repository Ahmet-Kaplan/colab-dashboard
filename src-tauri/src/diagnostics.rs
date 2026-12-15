use crate::colab;
use crate::config::{AppConfig, ServiceId};
use crate::state::{AppState, ColabAccountSummary};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticFormat {
    Log,
    Json,
    Markdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticExport {
    pub filename: String,
    pub content: String,
    pub redacted_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedDiagnosticFile {
    pub path: String,
    pub filename: String,
    pub redacted_count: usize,
}

/// Redacts secrets (HF tokens, API keys, Bearer tokens, Google OAuth codes/tokens, emails) and user home paths.
pub fn redact_sensitive(input: &str, config: &AppConfig) -> (String, usize) {
    redact_sensitive_with_accounts(input, config, &[])
}

pub fn redact_sensitive_with_accounts(
    input: &str,
    config: &AppConfig,
    accounts: &[ColabAccountSummary],
) -> (String, usize) {
    let emails: Vec<String> = accounts.iter().map(|a| a.email.clone()).collect();
    redact_sensitive_with_emails(input, config, &emails)
}

pub fn redact_sensitive_with_emails(
    input: &str,
    config: &AppConfig,
    known_emails: &[String],
) -> (String, usize) {
    let mut out = input.to_string();
    let mut count = 0usize;

    // 1. Exact configured secrets & known account emails first
    if let Some(hf) = config.hf_token.as_deref().map(str::trim).filter(|s| s.len() >= 4) {
        let matches = out.matches(hf).count();
        if matches > 0 {
            out = out.replace(hf, "<REDACTED_HF_TOKEN>");
            count += matches;
        }
    }
    if let Some(key) = config.api_key.as_deref().map(str::trim).filter(|s| s.len() >= 4) {
        let matches = out.matches(key).count();
        if matches > 0 {
            out = out.replace(key, "<REDACTED_API_KEY>");
            count += matches;
        }
    }
    if let Some(secret) = config
        .drive_client_secret
        .as_deref()
        .map(str::trim)
        .filter(|s| s.len() >= 4)
    {
        let matches = out.matches(secret).count();
        if matches > 0 {
            out = out.replace(secret, "<REDACTED_CLIENT_SECRET>");
            count += matches;
        }
    }
    for email in known_emails {
        let trimmed = email.trim();
        if trimmed.len() >= 5 && trimmed.contains('@') {
            let (next, c) = replace_ascii_case_insensitive(&out, trimmed, "<REDACTED_EMAIL>");
            out = next;
            count += c;
        }
    }

    // 2. Pattern-based redactions
    let (next, c) = redact_bearer_tokens(&out);
    out = next;
    count += c;

    let (next, c) = redact_prefixed_token(&out, "hf_", 8, "<REDACTED_HF_TOKEN>", |ch| {
        ch.is_ascii_alphanumeric()
    });
    out = next;
    count += c;

    let (next, c) = redact_prefixed_token(&out, "sk-colab-", 8, "<REDACTED_API_KEY>", |ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')
    });
    out = next;
    count += c;

    // Blender worker token: `bwt-` + 64 hex chars.
    let (next, c) = redact_prefixed_token(&out, "bwt-", 16, "<REDACTED_WORKER_TOKEN>", |ch| {
        ch.is_ascii_hexdigit()
    });
    out = next;
    count += c;

    let (next, c) = redact_prefixed_token(&out, "4/0A", 8, "<REDACTED_OAUTH_CODE>", |ch| {
        ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
    });
    out = next;
    count += c;

    let (next, c) = redact_prefixed_token(&out, "1//", 8, "<REDACTED_REFRESH_TOKEN>", |ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '~')
    });
    out = next;
    count += c;

    let (next, c) = redact_prefixed_token(&out, "ya29.", 8, "<REDACTED_ACCESS_TOKEN>", |ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.')
    });
    out = next;
    count += c;

    let (next, c) = redact_prefixed_token(&out, "AIza", 10, "<REDACTED_API_KEY>", |ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')
    });
    out = next;
    count += c;

    let (next, c) = redact_prefixed_token(&out, "GOCSPX-", 8, "<REDACTED_CLIENT_SECRET>", |ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')
    });
    out = next;
    count += c;

    let (next, c) = redact_json_secret_fields(&out);
    out = next;
    count += c;

    let (next, c) = redact_query_secret_params(&out);
    out = next;
    count += c;

    let (next, c) = redact_email_addresses(&out);
    out = next;
    count += c;

    let (next, c) = redact_home_paths(&out);
    out = next;
    count += c;

    (out, count)
}

/// Masks the Hugging Face token in a command line before it is printed anywhere.
///
/// Worker launch commands carry `HF_TOKEN='hf_…'`; the service log is shown in the UI (and ends
/// up in screenshots) and command lines are quoted in error messages. Replaces the configured
/// token and anything token-shaped (`hf_` + 8 or more alphanumerics), and nothing else: paths,
/// e-mail addresses and the rest of the command stay readable.
pub(crate) fn redact_command_secrets(line: &str, hf_token: Option<&str>) -> String {
    const MASK: &str = "<REDACTED_HF_TOKEN>";
    let mut out = line.to_string();
    if let Some(token) = hf_token.map(str::trim).filter(|t| t.len() >= 4) {
        out = out.replace(token, MASK);
    }
    redact_prefixed_token(&out, "hf_", 8, MASK, |ch| ch.is_ascii_alphanumeric()).0
}

/// Replaces every exact occurrence of each non-trivial (>= 8 chars) secret.
pub(crate) fn redact_exact_secrets(input: &str, secrets: &[(&str, &str)]) -> (String, usize) {
    let mut out = input.to_string();
    let mut count = 0usize;
    for (secret, placeholder) in secrets {
        let secret = secret.trim();
        if secret.len() < 8 {
            continue;
        }
        let n = out.matches(secret).count();
        if n > 0 {
            out = out.replace(secret, placeholder);
            count += n;
        }
    }
    (out, count)
}

fn replace_ascii_case_insensitive(input: &str, needle: &str, replacement: &str) -> (String, usize) {
    if needle.is_empty() {
        return (input.to_string(), 0);
    }
    let lower_input = input.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    if lower_input.len() != input.len() || lower_needle.len() != needle.len() {
        let matches = input.matches(needle).count();
        if matches > 0 {
            return (input.replace(needle, replacement), matches);
        }
        return (input.to_string(), 0);
    }

    let mut result = String::with_capacity(input.len());
    let mut count = 0usize;
    let mut cursor = 0usize;
    while let Some(rel) = lower_input[cursor..].find(&lower_needle) {
        let match_start = cursor + rel;
        result.push_str(&input[cursor..match_start]);
        result.push_str(replacement);
        cursor = match_start + lower_needle.len();
        count += 1;
    }
    if count == 0 {
        return (input.to_string(), 0);
    }
    result.push_str(&input[cursor..]);
    (result, count)
}

const JSON_SECRET_KEYS: &[(&str, &str, usize)] = &[
    ("refresh_token", "<REDACTED_REFRESH_TOKEN>", 1),
    ("access_token", "<REDACTED_ACCESS_TOKEN>", 1),
    ("id_token", "<REDACTED_ID_TOKEN>", 1),
    ("client_secret", "<REDACTED_CLIENT_SECRET>", 1),
    ("drive_client_secret", "<REDACTED_CLIENT_SECRET>", 1),
    ("code_verifier", "<REDACTED>", 1),
    ("runtime_proxy_token", "<REDACTED>", 1),
    ("x-goog-colab-token", "<REDACTED>", 1),
    ("x-colab-runtime-proxy-token", "<REDACTED>", 1),
    ("api_key", "<REDACTED_API_KEY>", 1),
    ("x-api-key", "<REDACTED_API_KEY>", 1),
    ("hf_token", "<REDACTED_HF_TOKEN>", 1),
    ("token", "<REDACTED>", 12),
];

fn redact_json_secret_fields(input: &str) -> (String, usize) {
    let mut result = String::with_capacity(input.len());
    let mut count = 0usize;
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let escaped_delim = bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'"');
        let plain_delim = bytes[i] == b'"';
        if escaped_delim || plain_delim {
            let delim_len = if escaped_delim { 2 } else { 1 };
            let delim = if escaped_delim { "\\\"" } else { "\"" };
            let key_start = i + delim_len;
            if let Some(rel_end) = input[key_start..].find(delim) {
                let key_end = key_start + rel_end;
                let key = &input[key_start..key_end];
                if let Some(&(_, placeholder, min_len)) = JSON_SECRET_KEYS
                    .iter()
                    .find(|&&(k, _, _)| key.eq_ignore_ascii_case(k))
                {
                    let mut j = key_end + delim_len;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b':' {
                        j += 1;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        let has_val_open = if escaped_delim {
                            bytes.get(j) == Some(&b'\\') && bytes.get(j + 1) == Some(&b'"')
                        } else {
                            bytes.get(j) == Some(&b'"')
                        };
                        if has_val_open {
                            let val_start = j + delim_len;
                            let mut val_end = val_start;
                            if escaped_delim {
                                let mut inner_escaped = false;
                                while val_end < bytes.len() {
                                    let b = bytes[val_end];
                                    if b == b'\\' {
                                        if bytes.get(val_end + 1) == Some(&b'"') {
                                            if inner_escaped {
                                                inner_escaped = false;
                                                val_end += 2;
                                                continue;
                                            }
                                            break;
                                        } else if bytes.get(val_end + 1) == Some(&b'\\') {
                                            inner_escaped = !inner_escaped;
                                            val_end += 2;
                                            continue;
                                        } else if let Some(&next_b) = bytes.get(val_end + 1) {
                                            inner_escaped = false;
                                            if next_b < 0x80 {
                                                val_end += 2;
                                                continue;
                                            }
                                        }
                                    } else if b == b'"' {
                                        val_end = bytes.len();
                                        break;
                                    } else {
                                        inner_escaped = false;
                                    }
                                    val_end += 1;
                                }
                            } else {
                                let mut escaped = false;
                                while val_end < bytes.len() {
                                    let b = bytes[val_end];
                                    if escaped {
                                        escaped = false;
                                    } else if b == b'\\' {
                                        escaped = true;
                                    } else if b == b'"' {
                                        break;
                                    }
                                    val_end += 1;
                                }
                            }
                            if val_end < bytes.len() {
                                let val = &input[val_start..val_end];
                                if val.len() >= min_len && !val.starts_with("<REDACTED") {
                                    result.push_str(&input[i..val_start]);
                                    result.push_str(placeholder);
                                    result.push_str(delim);
                                    count += 1;
                                    i = val_end + delim_len;
                                    continue;
                                }
                            }
                        }
                    }
                }
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        result.push(ch);
        i += ch.len_utf8();
    }

    (result, count)
}

fn redact_query_secret_params(input: &str) -> (String, usize) {
    const PARAMS: &[&str] = &[
        "refresh_token=",
        "access_token=",
        "client_secret=",
        "code_verifier=",
        "id_token=",
        "code=",
    ];

    let mut result = String::with_capacity(input.len());
    let mut count = 0usize;
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let matched = PARAMS.iter().find(|&&p| {
            if !bytes
                .get(i..i + p.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(p.as_bytes()))
                || i + p.len() >= bytes.len()
            {
                return false;
            }
            if i == 0 {
                true
            } else {
                let prev = bytes[i - 1];
                matches!(prev, b'?' | b'&' | b';' | b'\'' | b'"') || prev.is_ascii_whitespace()
            }
        });

        if let Some(&param) = matched {
            let val_start = i + param.len();
            let mut val_end = val_start;
            while val_end < bytes.len() {
                let b = bytes[val_end];
                if b.is_ascii_whitespace() || matches!(b, b'&' | b'"' | b'\'' | b'#' | b')' | b'\\') {
                    break;
                }
                val_end += 1;
            }
            let val = &input[val_start..val_end];
            if !val.is_empty() && !val.starts_with("<REDACTED") {
                result.push_str(&input[i..val_start]);
                result.push_str("<REDACTED>");
                count += 1;
                i = val_end;
                continue;
            }
        }

        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        result.push(ch);
        i += ch.len_utf8();
    }

    (result, count)
}

fn is_email_local_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn is_email_domain_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')
}

fn is_valid_email_domain(domain: &str) -> bool {
    if domain.len() < 4 || !domain.contains('.') {
        return false;
    }
    let parts: Vec<&str> = domain.split('.').collect();
    if parts.iter().any(|p| p.is_empty() || p.starts_with('-') || p.ends_with('-')) {
        return false;
    }
    let tld = parts.last().copied().unwrap_or("");
    tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic())
}

fn redact_email_addresses(input: &str) -> (String, usize) {
    let mut result = String::with_capacity(input.len());
    let mut count = 0usize;
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if is_email_local_char(bytes[i]) {
            let prev_ok = i == 0 || !is_email_local_char(bytes[i - 1]);
            if prev_ok {
                let mut j = i;
                while j < bytes.len() && is_email_local_char(bytes[j]) {
                    j += 1;
                }
                if j > i && j < bytes.len() && bytes[j] == b'@' {
                    let dom_start = j + 1;
                    let mut dom_end = dom_start;
                    while dom_end < bytes.len() && is_email_domain_char(bytes[dom_end]) {
                        dom_end += 1;
                    }
                    while dom_end > dom_start && matches!(bytes[dom_end - 1], b'.' | b'-') {
                        dom_end -= 1;
                    }
                    let domain = &input[dom_start..dom_end];
                    if is_valid_email_domain(domain) {
                        result.push_str("<REDACTED_EMAIL>");
                        count += 1;
                        i = dom_end;
                        continue;
                    }
                }
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        result.push(ch);
        i += ch.len_utf8();
    }

    (result, count)
}

fn redact_bearer_tokens(input: &str) -> (String, usize) {
    let mut result = String::with_capacity(input.len());
    let mut count = 0usize;
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes
            .get(i..i + 7)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"bearer "))
        {
            let token_start = i + 7;
            let mut token_end = token_start;
            while token_end < bytes.len() {
                let b = bytes[token_end];
                if b.is_ascii_whitespace()
                    || matches!(b, b'"' | b'\'' | b',' | b';' | b')' | b']' | b'}' | b'\\')
                {
                    break;
                }
                token_end += 1;
            }
            let token = &input[token_start..token_end];
            if !token.is_empty() && !token.starts_with("<REDACTED") {
                result.push_str(&input[i..token_start]);
                result.push_str("<REDACTED>");
                count += 1;
                i = token_end;
                continue;
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        result.push(ch);
        i += ch.len_utf8();
    }

    (result, count)
}

fn redact_prefixed_token<F>(
    input: &str,
    prefix: &str,
    min_suffix_len: usize,
    replacement: &str,
    is_token_char: F,
) -> (String, usize)
where
    F: Fn(char) -> bool,
{
    let mut result = String::with_capacity(input.len());
    let mut count = 0usize;
    let mut i = 0;

    while i < input.len() {
        if input[i..].starts_with(prefix) {
            let suffix_start = i + prefix.len();
            let mut end = suffix_start;
            let mut char_count = 0;
            for ch in input[suffix_start..].chars() {
                if is_token_char(ch) {
                    end += ch.len_utf8();
                    char_count += 1;
                } else {
                    break;
                }
            }
            if char_count >= min_suffix_len {
                result.push_str(replacement);
                count += 1;
                i = end;
                continue;
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        result.push(ch);
        i += ch.len_utf8();
    }

    (result, count)
}

fn redact_home_paths(input: &str) -> (String, usize) {
    let mut result = String::with_capacity(input.len());
    let mut count = 0usize;
    let mut i = 0;

    while i < input.len() {
        let rest = &input[i..];

        // Unix: /home/<user> or /Users/<user>
        let unix_prefix = if rest.starts_with("/home/") {
            Some("/home/")
        } else if rest.starts_with("/Users/") {
            Some("/Users/")
        } else {
            None
        };

        if let Some(prefix) = unix_prefix {
            let user_start = i + prefix.len();
            let mut end = user_start;
            for ch in input[user_start..].chars() {
                if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                    end += ch.len_utf8();
                } else {
                    break;
                }
            }
            if end > user_start {
                result.push_str("<HOME>");
                count += 1;
                i = end;
                continue;
            }
        }

        // Windows: C:\Users\<user> or C:/Users/<user>
        let b = rest.as_bytes();
        if b.len() >= 10
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2..].starts_with(b"\\Users\\") || b[2..].starts_with(b"/Users/"))
        {
            let user_start = i + 9;
            let mut end = user_start;
            for ch in input[user_start..].chars() {
                if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                    end += ch.len_utf8();
                } else {
                    break;
                }
            }
            if end > user_start {
                result.push_str("<HOME>");
                count += 1;
                i = end;
                continue;
            }
        }

        let Some(ch) = rest.chars().next() else {
            break;
        };
        result.push(ch);
        i += ch.len_utf8();
    }

    (result, count)
}

fn redact_json_secret_array(
    arr: &mut [serde_json::Value],
    placeholder: &str,
    min_len: usize,
    config: &AppConfig,
    accounts: &[ColabAccountSummary],
) -> usize {
    let mut total = 0usize;
    for item in arr.iter_mut() {
        match item {
            serde_json::Value::String(sv) => {
                if sv.len() >= min_len && !sv.starts_with("<REDACTED") {
                    *sv = placeholder.to_string();
                    total += 1;
                } else {
                    total += redact_json_value(item, config, accounts);
                }
            }
            serde_json::Value::Array(inner) => {
                total += redact_json_secret_array(inner, placeholder, min_len, config, accounts);
            }
            _ => {
                total += redact_json_value(item, config, accounts);
            }
        }
    }
    total
}

fn redact_json_value(
    value: &mut serde_json::Value,
    config: &AppConfig,
    accounts: &[ColabAccountSummary],
) -> usize {
    match value {
        serde_json::Value::String(s) => {
            let (redacted, c) = redact_sensitive_with_accounts(s, config, accounts);
            *s = redacted;
            c
        }
        serde_json::Value::Array(arr) => arr
            .iter_mut()
            .map(|item| redact_json_value(item, config, accounts))
            .sum(),
        serde_json::Value::Object(map) => {
            let mut total = 0usize;
            for (k, v) in map.iter_mut() {
                if let Some(&(_, placeholder, min_len)) = JSON_SECRET_KEYS
                    .iter()
                    .find(|&&(key_name, _, _)| k.eq_ignore_ascii_case(key_name))
                {
                    match v {
                        serde_json::Value::String(sv) => {
                            if sv.len() >= min_len && !sv.starts_with("<REDACTED") {
                                *sv = placeholder.to_string();
                                total += 1;
                                continue;
                            }
                        }
                        serde_json::Value::Array(arr) => {
                            total += redact_json_secret_array(
                                arr,
                                placeholder,
                                min_len,
                                config,
                                accounts,
                            );
                            continue;
                        }
                        _ => {}
                    }
                }
                total += redact_json_value(v, config, accounts);
            }
            total
        }
        _ => 0,
    }
}

pub async fn build_diagnostic_export(
    state: &Arc<AppState>,
    format: DiagnosticFormat,
    service_filter: Option<ServiceId>,
) -> DiagnosticExport {
    let config = state.config.read().await.clone();
    let services = state.services.read().await.clone();
    let usage = state.usage.read().await.clone();
    let logs = state.get_logs(service_filter, Some(300)).await;
    let mcp_activity = state.get_mcp_activity(Some(50)).await;
    let accounts = state.list_account_summaries().await;
    let active_account_id = state.active_account_id().await;
    let setup = colab::check_setup_for_state(state).await;

    let sanitized_accounts: Vec<ColabAccountSummary> = accounts
        .iter()
        .enumerate()
        .map(|(idx, acct)| {
            let mut safe_usage = acct.usage.clone();
            if let Some(ref mut u) = safe_usage {
                u.raw_output = None;
            }
            ColabAccountSummary {
                id: acct.id.clone(),
                email: "<REDACTED_EMAIL>".to_string(),
                label: format!("Account {}", idx + 1),
                added_at: acct.added_at.clone(),
                is_active: acct.is_active,
                reauth_required: acct.reauth_required,
                usage: safe_usage,
            }
        })
        .collect();

    let app_version = env!("CARGO_PKG_VERSION");
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let stamp = Utc::now().format("%Y%m%d-%H%M%S");
    let svc_tag = service_filter
        .map(|s| format!("-{}", s.as_str()))
        .unwrap_or_default();

    let (ext, content, redacted_count) = match format {
        DiagnosticFormat::Log => {
            let mut lines = Vec::with_capacity(logs.len() + 3);
            lines.push(format!(
                "# Colab Dashboard v{app_version} ({os}/{arch}) — Diagnostics Log"
            ));
            lines.push(format!(
                "# Generated: {} | Colab CLI: {}",
                Utc::now().to_rfc3339(),
                setup.cli_version.as_deref().unwrap_or("not detected")
            ));
            for entry in &logs {
                let svc = entry
                    .service
                    .map(|s| s.as_str())
                    .unwrap_or("system");
                lines.push(format!(
                    "[{}] [{:?}] [{}] {}",
                    entry.timestamp.to_rfc3339(),
                    entry.level,
                    svc,
                    entry.message
                ));
            }
            let (content, count) =
                redact_sensitive_with_accounts(&lines.join("\n"), &config, &accounts);
            ("log", content, count)
        }
        DiagnosticFormat::Json => {
            let mut total_redactions = 0usize;
            let mut safe_cfg = config.clone();
            if let Some(ref hf) = safe_cfg.hf_token {
                if !hf.is_empty() && !hf.starts_with("<REDACTED") {
                    total_redactions += 1;
                }
                safe_cfg.hf_token = Some("<REDACTED_HF_TOKEN>".to_string());
            }
            if let Some(ref secret) = safe_cfg.drive_client_secret {
                if !secret.is_empty() && !secret.starts_with("<REDACTED") {
                    total_redactions += 1;
                }
                safe_cfg.drive_client_secret = Some("<REDACTED_CLIENT_SECRET>".to_string());
            }
            if let Some(ref key) = safe_cfg.api_key {
                if !key.is_empty() && !key.starts_with("<REDACTED") {
                    total_redactions += 1;
                }
                safe_cfg.api_key = Some("<REDACTED_API_KEY>".to_string());
            }
            let mut safe_usage = usage.clone();
            if let Some(raw) = safe_usage.raw_output.take() {
                if !raw.is_empty() {
                    total_redactions += 1;
                }
            }
            for acct in &accounts {
                if !acct.email.trim().is_empty() {
                    total_redactions += 1;
                }
                if !acct.label.trim().is_empty() {
                    total_redactions += 1;
                }
            }
            let mut payload = json!({
                "app_version": app_version,
                "os": os,
                "arch": arch,
                "generated_at": Utc::now().to_rfc3339(),
                "colab_cli": {
                    "found": setup.cli_found,
                    "version": setup.cli_version,
                    "authenticated": setup.authenticated,
                    "error": setup.error,
                },
                "active_account_id": active_account_id,
                "accounts": sanitized_accounts,
                "config": safe_cfg,
                "services": services,
                "usage": safe_usage,
                "metrics": state.metrics.snapshot(),
                "mcp_activity": mcp_activity,
                "logs": logs,
            });
            total_redactions += redact_json_value(&mut payload, &config, &accounts);
            let serialized =
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
            ("json", serialized, total_redactions)
        }
        DiagnosticFormat::Markdown => {
            let mut md = String::new();
            md.push_str("## Environment\n");
            md.push_str(&format!("- **App Version:** `v{app_version}`\n"));
            md.push_str(&format!("- **OS / Arch:** `{os} / {arch}`\n"));
            md.push_str(&format!(
                "- **Colab CLI:** `{}` (authenticated: `{}`)\n",
                setup.cli_version.as_deref().unwrap_or("not detected"),
                setup.authenticated
            ));
            md.push_str(&format!(
                "- **API Port:** `{}` | **Auto-Wake:** `{}` | **Drive Cache:** `{}`\n\n",
                config.api_port, config.auto_wake, config.use_drive_cache
            ));

            if !sanitized_accounts.is_empty() {
                md.push_str("## Accounts (Redacted)\n");
                md.push_str("| ID | Active | Balance CU | Rate/hr | Assignments |\n");
                md.push_str("| --- | --- | --- | --- | --- |\n");
                for acct in &sanitized_accounts {
                    let bal = acct
                        .usage
                        .as_ref()
                        .and_then(|u| u.balance_cu)
                        .map(|v| format!("{v:.2}"))
                        .unwrap_or_else(|| "-".to_string());
                    let rate = acct
                        .usage
                        .as_ref()
                        .and_then(|u| u.usage_rate_per_hour)
                        .map(|v| format!("{v:.2}"))
                        .unwrap_or_else(|| "-".to_string());
                    let assign = acct
                        .usage
                        .as_ref()
                        .map(|u| u.active_assignments.to_string())
                        .unwrap_or_else(|| "-".to_string());
                    md.push_str(&format!(
                        "| `{}` | `{}` | {} | {} | {} |\n",
                        acct.id, acct.is_active, bal, rate, assign
                    ));
                }
                md.push('\n');
            }

            md.push_str("## Service States\n");
            md.push_str("| Service | Status | Model | GPU | Stage | Last Error |\n");
            md.push_str("| --- | --- | --- | --- | --- | --- |\n");
            for svc in ServiceId::all() {
                if let Some(rt) = services.get(&svc) {
                    let gpu = config
                        .services
                        .get(&svc)
                        .map(|c| c.gpu.as_cli_arg())
                        .unwrap_or("-");
                    let model = rt.active_model_id.as_deref().unwrap_or("-");
                    let err = rt.error_message.as_deref().unwrap_or("-");
                    md.push_str(&format!(
                        "| `{}` | `{:?}` | `{}` | `{}` | `{:?}` | {} |\n",
                        svc.as_str(),
                        rt.status,
                        model,
                        gpu,
                        rt.progress.stage,
                        err
                    ));
                }
            }

            if !mcp_activity.is_empty() {
                md.push_str("\n## Recent MCP Activity (Redacted)\n");
                md.push_str("| Time | Client | Tool | Status | Duration |\n");
                md.push_str("| --- | --- | --- | --- | --- |\n");
                for rec in mcp_activity.iter().take(20) {
                    let dur = rec
                        .duration_ms
                        .map(|ms| format!("{ms}ms"))
                        .unwrap_or_else(|| "-".to_string());
                    md.push_str(&format!(
                        "| `{}` | `{}` | `{}` | `{:?}` | {} |\n",
                        rec.timestamp, rec.client_name, rec.tool_name, rec.status, dur
                    ));
                }
            }

            md.push_str("\n## Recent Logs (Redacted)\n```log\n");
            for entry in logs.iter().rev().take(120).collect::<Vec<_>>().into_iter().rev() {
                let svc = entry.service.map(|s| s.as_str()).unwrap_or("system");
                md.push_str(&format!(
                    "[{}] [{:?}] [{}] {}\n",
                    entry.timestamp.format("%H:%M:%S"),
                    entry.level,
                    svc,
                    entry.message
                ));
            }
            md.push_str("```\n");
            let (content, count) = redact_sensitive_with_accounts(&md, &config, &accounts);
            ("md", content, count)
        }
    };

    // Secrets that live outside `AppConfig` (Blender key file, current worker token): exact match
    // on the final text, so a hand-edited key without a known prefix is caught too.
    let worker_token = state.blender_worker_token();
    let (content, runtime_count) = redact_exact_secrets(
        &content,
        &[
            (state.blender_api_key.as_str(), "<REDACTED_BLENDER_API_KEY>"),
            (
                worker_token
                    .as_ref()
                    .map(|t| t.expose())
                    .unwrap_or_default(),
                "<REDACTED_WORKER_TOKEN>",
            ),
        ],
    );
    let redacted_count = redacted_count + runtime_count;

    let filename = format!("colab-dashboard-diagnostics{svc_tag}-{stamp}.{ext}");

    DiagnosticExport {
        filename,
        content,
        redacted_count,
    }
}

pub fn save_diagnostic_export(export: &DiagnosticExport) -> Result<SavedDiagnosticFile, String> {
    let dir = dirs::download_dir()
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| {
            dirs::config_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("colab-dashboard")
                .join("exports")
        });

    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create export directory: {e}"))?;

    let path = dir.join(&export.filename);
    std::fs::write(&path, &export.content)
        .map_err(|e| format!("Failed to write diagnostic export: {e}"))?;

    Ok(SavedDiagnosticFile {
        path: path.display().to_string(),
        filename: export.filename.clone(),
        redacted_count: export.redacted_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_command_secrets_masks_only_the_hf_token() {
        let line = "ssh -s colabdash-qwen_vl -- bash -lc 'MODEL_REPO='\\''org/model'\\'' \
                    HF_TOKEN='\\''hf_AbCdEf123456789'\\'' HUGGING_FACE_HUB_TOKEN='\\''hf_AbCdEf123456789'\\'' \
                    PORT=8000 HF_HOME=/content/hf_cache python /home/me/w.py'";
        let shown = redact_command_secrets(line, Some("hf_AbCdEf123456789"));
        assert!(!shown.contains("AbCdEf123456789"), "{shown}");
        assert_eq!(shown.matches("<REDACTED_HF_TOKEN>").count(), 2);
        for kept in ["HF_TOKEN=", "PORT=8000", "/content/hf_cache", "/home/me/w.py", "org/model"] {
            assert!(shown.contains(kept), "{kept} missing in {shown}");
        }

        // A token that is not the configured one (or no configured token) is caught by shape.
        assert_eq!(
            redact_command_secrets("HF_TOKEN='hf_ZZZZ9999yyyy' x=/a/hf_cache", None),
            "HF_TOKEN='<REDACTED_HF_TOKEN>' x=/a/hf_cache"
        );
        // A configured token without the usual prefix is masked by value.
        assert_eq!(
            redact_command_secrets("HF_TOKEN='custom-secret'", Some(" custom-secret ")),
            "HF_TOKEN='<REDACTED_HF_TOKEN>'"
        );
        assert_eq!(redact_command_secrets("sessions --json", Some("")), "sessions --json");
    }

    #[test]
    fn redacts_tokens_oauth_bearer_and_home_paths() {
        let cfg = AppConfig {
            hf_token: Some("hf_SuperSecretToken123456".to_string()),
            api_key: Some("my-local-secret-key".to_string()),
            ..Default::default()
        };

        let sample = "\
Authorization: Bearer sk-live-abcdef123456
Using token hf_SuperSecretToken123456 and hf_AnotherLeakedToken98765
API key: my-local-secret-key
OAuth code: 4/0ATx3LYmAbCdEfGhIjKlMnOpQrStUvWxYz
Linux path: /home/alice/projects/app
macOS path: /Users/bob/Downloads/file.log
Windows path: C:\\Users\\charlie\\AppData\\Local\\colab
";

        let (redacted, count) = redact_sensitive(sample, &cfg);
        assert!(count >= 7, "expected >= 7 redactions, got {count}");
        assert!(!redacted.contains("sk-live-abcdef123456"));
        assert!(!redacted.contains("hf_SuperSecretToken123456"));
        assert!(!redacted.contains("hf_AnotherLeakedToken98765"));
        assert!(!redacted.contains("my-local-secret-key"));
        assert!(!redacted.contains("4/0ATx3LYm"));
        assert!(!redacted.contains("/home/alice"));
        assert!(!redacted.contains("/Users/bob"));
        assert!(!redacted.contains("C:\\Users\\charlie"));
        assert!(redacted.contains("<HOME>/projects/app"));
        assert!(redacted.contains("<HOME>/Downloads/file.log"));
        assert!(redacted.contains("<HOME>\\AppData\\Local\\colab"));
    }

    #[test]
    fn redacts_emails_oauth_refresh_access_client_secret_and_preserves_colab_runtime() {
        let cfg = AppConfig::default();
        let accts = vec![ColabAccountSummary {
            id: "acc_1".to_string(),
            email: "Alice.Example@example.org".to_string(),
            label: "Primary".to_string(),
            added_at: "2026-11-28T00:00:00Z".to_string(),
            is_active: true,
            usage: None,
            ..Default::default()
        }];
        let sample = concat!(
            "ssh root@colab-runtime -o ProxyCommand=colab\n",
            "User email: alice.example@example.org and backup-user@company.co.uk\n",
            "Refresh: 1//0gFakeRefreshTokenSecret999\n",
            "Access: ya29.a0FakeAccessTokenSecret999\n",
            "Google API key: AIzaSyFakeApiKey1234567890\n",
            "Client secret: GOCSPX-FakeClientSecret12345\n",
            "JSON: {\"refresh_token\":\"my-rt-val\",\"access_token\":\"my-at-val\",\"client_secret\":\"my-cs-val\"}\n",
            "URL: https://oauth.example.test/cb?code=secretcode123&refresh_token=urlrt999&client_secret=urlcs888\n",
        );
        let (redacted, count) = redact_sensitive_with_accounts(sample, &cfg, &accts);
        assert!(count >= 10, "expected >= 10 redactions, got {count}");
        assert!(redacted.contains("root@colab-runtime"));
        assert!(!redacted.to_ascii_lowercase().contains("alice.example@example.org"));
        assert!(!redacted.contains("backup-user@company.co.uk"));
        assert!(!redacted.contains("1//0gFakeRefreshTokenSecret999"));
        assert!(!redacted.contains("ya29.a0FakeAccessTokenSecret999"));
        assert!(!redacted.contains("AIzaSyFakeApiKey1234567890"));
        assert!(!redacted.contains("GOCSPX-FakeClientSecret12345"));
        assert!(!redacted.contains("my-rt-val"));
        assert!(!redacted.contains("my-at-val"));
        assert!(!redacted.contains("my-cs-val"));
        assert!(!redacted.contains("secretcode123"));
        assert!(!redacted.contains("urlrt999"));
        assert!(!redacted.contains("urlcs888"));
    }

    #[tokio::test]
    async fn diagnostic_export_json_remains_valid_json_and_redacts_accounts() {
        use crate::accounts::AccountRecord;
        use crate::state::LogLevel;

        let state = AppState::new(AppConfig::default());
        state
            .upsert_account_record(
                AccountRecord {
                    id: "acc_diag".to_string(),
                    email: "secret.user@example.com".to_string(),
                    label: "Personal Secret Label".to_string(),
                    added_at: "2026-11-28T00:00:00Z".to_string(),
                    last_usage: None,
                    ..Default::default()
                },
                true,
            )
            .await
            .unwrap();
        state
            .push_log(
                None,
                LogLevel::Info,
                "Leaky log for secret.user@example.com token=1//0gLeakyToken123456 ya29.LeakyAccessToken123",
            )
            .await;

        let export_json = build_diagnostic_export(&state, DiagnosticFormat::Json, None).await;
        assert!(!export_json.content.contains("secret.user@example.com"));
        assert!(!export_json.content.contains("Personal Secret Label"));
        assert!(!export_json.content.contains("1//0gLeakyToken123456"));
        assert!(!export_json.content.contains("ya29.LeakyAccessToken123"));
        let parsed: serde_json::Value =
            serde_json::from_str(&export_json.content).expect("Json export must remain valid JSON");
        assert_eq!(parsed["active_account_id"], "acc_diag");
        assert_eq!(parsed["accounts"][0]["email"], "<REDACTED_EMAIL>");

        let export_md = build_diagnostic_export(&state, DiagnosticFormat::Markdown, None).await;
        assert!(export_md.content.contains("## Accounts (Redacted)"));
        assert!(!export_md.content.contains("secret.user@example.com"));
        assert!(!export_md.content.contains("1//0gLeakyToken123456"));
    }

    #[tokio::test]
    async fn diag_export_json_valid_with_quoted_logs() {
        use crate::state::LogLevel;

        let state = AppState::new(AppConfig::default());
        state
            .push_log(
                None,
                LogLevel::Info,
                r#"Callback url="https://cb.test/?code=secretCode123""#,
            )
            .await;
        state
            .push_log(
                None,
                LogLevel::Info,
                r#"Header auth="Bearer secretBearer123""#,
            )
            .await;

        let export_json = build_diagnostic_export(&state, DiagnosticFormat::Json, None).await;
        let parsed: serde_json::Value =
            serde_json::from_str(&export_json.content).expect("Json export must parse cleanly");
        assert!(!export_json.content.contains("secretCode123"));
        assert!(!export_json.content.contains("secretBearer123"));
        assert_eq!(
            parsed["logs"][0]["message"],
            r#"Callback url="https://cb.test/?code=<REDACTED>""#
        );
        assert_eq!(
            parsed["logs"][1]["message"],
            r#"Header auth="Bearer <REDACTED>""#
        );
        assert!(export_json.redacted_count >= 2);
    }

    #[tokio::test]
    async fn diag_export_json_win_path() {
        use crate::state::LogLevel;

        let state = AppState::new(AppConfig::default());
        state
            .push_log(
                None,
                LogLevel::Info,
                r"WinPath C:\Users\charlie\AppData\Local\colab",
            )
            .await;

        let export_json = build_diagnostic_export(&state, DiagnosticFormat::Json, None).await;
        let parsed: serde_json::Value =
            serde_json::from_str(&export_json.content).expect("Json export must parse cleanly");
        assert!(!export_json.content.contains("charlie"));
        assert_eq!(
            parsed["logs"][0]["message"],
            r"WinPath <HOME>\AppData\Local\colab"
        );
    }

    #[tokio::test]
    async fn diag_export_json_escaped_json_secrets() {
        use crate::state::LogLevel;

        let state = AppState::new(AppConfig::default());
        state
            .record_usage_sample(
                Some(50.0),
                Some(1.0),
                1,
                "raw output token 1//abcd1234".to_string(),
            )
            .await;
        state
            .push_log(
                None,
                LogLevel::Info,
                r#"Payload {"refresh_token":"json_in_log_rt","client_secret":"json_in_log_cs"}"#,
            )
            .await;

        let export_json = build_diagnostic_export(&state, DiagnosticFormat::Json, None).await;
        let parsed: serde_json::Value =
            serde_json::from_str(&export_json.content).expect("Json export must parse cleanly");
        assert!(!export_json.content.contains("json_in_log_rt"));
        assert!(!export_json.content.contains("json_in_log_cs"));
        assert!(!export_json.content.contains("1//abcd1234"));
        assert!(parsed["usage"]["raw_output"].is_null());
        assert_eq!(
            parsed["logs"][0]["message"],
            r#"Payload {"refresh_token":"<REDACTED_REFRESH_TOKEN>","client_secret":"<REDACTED_CLIENT_SECRET>"}"#
        );
    }

    #[test]
    fn diag_email_trailing_period() {
        let cfg = AppConfig::default();
        let (redacted, count) = redact_sensitive_with_accounts(
            "Failed for bob@company.org. Keep root@colab-runtime and root@colab-runtime.",
            &cfg,
            &[],
        );
        assert_eq!(count, 1);
        assert!(!redacted.contains("bob@company.org"));
        assert!(redacted.contains("Failed for <REDACTED_EMAIL>."));
        assert!(redacted.contains("root@colab-runtime"));
        assert!(redacted.contains("root@colab-runtime."));
    }

    #[test]
    fn diag_short_refresh_token_8chars() {
        let cfg = AppConfig::default();
        let (redacted, count) = redact_sensitive_with_accounts(
            "token 1//abcd1234 access ya29.abcd1234",
            &cfg,
            &[],
        );
        assert_eq!(count, 2);
        assert!(!redacted.contains("1//abcd1234"));
        assert!(!redacted.contains("ya29.abcd1234"));
        assert!(redacted.contains("<REDACTED_REFRESH_TOKEN>"));
        assert!(redacted.contains("<REDACTED_ACCESS_TOKEN>"));
    }

    #[test]
    fn redact_query_and_bearer_stop_before_backslash() {
        let cfg = AppConfig::default();
        let (redacted, count) = redact_sensitive_with_accounts(
            r#"url=\"https://cb.test/?code=secretCode123\" auth=\"Bearer secretBearer123\""#,
            &cfg,
            &[],
        );
        assert_eq!(count, 2);
        assert_eq!(
            redacted,
            r#"url=\"https://cb.test/?code=<REDACTED>\" auth=\"Bearer <REDACTED>\""#
        );
    }

    /// The Drive OAuth client secret (`drive_client_secret`) never leaves through an export:
    /// not as a config value, and not when a log line happens to echo it.
    #[tokio::test]
    async fn drive_client_secret_is_redacted_in_every_export_format() {
        use crate::state::LogLevel;
        let secret = "fixture-drive-client-secret-0001";
        let state = AppState::new(AppConfig {
            drive_client_id: Some("fixture-client-id.apps.example".to_string()),
            drive_client_secret: Some(secret.to_string()),
            ..Default::default()
        });
        state
            .push_log(
                None,
                LogLevel::Error,
                format!("Google Drive setup failed: invalid_client ({secret})"),
            )
            .await;
        for format in [
            DiagnosticFormat::Json,
            DiagnosticFormat::Markdown,
            DiagnosticFormat::Log,
        ] {
            let export = build_diagnostic_export(&state, format, None).await;
            assert!(
                !export.content.contains(secret),
                "{format:?} export leaks the Drive client secret"
            );
            assert!(export.redacted_count >= 1, "{format:?}");
        }
        let json = build_diagnostic_export(&state, DiagnosticFormat::Json, None).await;
        let parsed: serde_json::Value = serde_json::from_str(&json.content).unwrap();
        assert!(json.content.contains("<REDACTED_CLIENT_SECRET>"));
        // The id is not a secret and helps support; it stays.
        assert!(json.content.contains("fixture-client-id.apps.example"), "{parsed}");
        let (text, n) = redact_sensitive(&format!("x {secret} y"), &*state.config.read().await);
        assert_eq!((text.as_str(), n), ("x <REDACTED_CLIENT_SECRET> y", 1));
    }

    #[tokio::test]
    async fn diag_export_log_succeeds_without_panic_and_redacts() {
        use crate::accounts::AccountRecord;
        use crate::state::LogLevel;

        // Empty state — previously panicked unconditionally on header em-dash '—'
        let empty_state = AppState::new(AppConfig::default());
        let empty_log = build_diagnostic_export(&empty_state, DiagnosticFormat::Log, None).await;
        assert!(empty_log.filename.ends_with(".log"));
        assert!(empty_log.content.contains("Diagnostics Log"));

        // Populated adversarial state with UTF-8 multi-byte chars, emails, tokens, escaped JSON
        let state = AppState::new(AppConfig {
            hf_token: Some("hf_LogExportSecret123456".to_string()),
            api_key: Some("log-export-api-key".to_string()),
            ..Default::default()
        });
        state
            .upsert_account_record(
                AccountRecord {
                    id: "acc_log".to_string(),
                    email: "turkish.tester@example.org".to_string(),
                    label: "Türkçe Hesap 🚀".to_string(),
                    added_at: "2026-11-28T00:00:00Z".to_string(),
                    last_usage: None,
                    ..Default::default()
                },
                true,
            )
            .await
            .unwrap();
        state
            .push_log(
                None,
                LogLevel::Info,
                r#"Merhaba ğüşöçıİ — 🚀 turkish.tester@example.org Bearer bearerSecret999 ?code=oauthCode999 Body: "{\"refresh_token\":\"log_escaped_rt\",\"client_secret\":\"log_escaped_cs\"}""#,
            )
            .await;

        let export = build_diagnostic_export(&state, DiagnosticFormat::Log, None).await;
        assert!(export.redacted_count >= 5);
        assert!(export.content.contains("ğüşöçıİ — 🚀"));
        assert!(!export.content.contains("turkish.tester@example.org"));
        assert!(!export.content.contains("bearerSecret999"));
        assert!(!export.content.contains("oauthCode999"));
        assert!(!export.content.contains("log_escaped_rt"));
        assert!(!export.content.contains("log_escaped_cs"));
        assert!(export.content.contains("<REDACTED_EMAIL>"));
        assert!(export.content.contains("Bearer <REDACTED>"));
        assert!(export.content.contains("?code=<REDACTED>"));
        assert!(export.content.contains("<REDACTED_REFRESH_TOKEN>"));
        assert!(export.content.contains("<REDACTED_CLIENT_SECRET>"));
    }

    #[test]
    fn utf8_multibyte_inputs_never_panic_redactors() {
        let cfg = AppConfig::default();
        let accts = vec![ColabAccountSummary {
            id: "acc_utf8".to_string(),
            email: "alice@example.org".to_string(),
            label: "Çiğdem 🚀".to_string(),
            added_at: "2026-11-28T00:00:00Z".to_string(),
            is_active: true,
            usage: None,
            ..Default::default()
        }];

        let primary = "x—y abc—defghijklmnop ğüşöçıİ 🚀 a — b ?code=abc&refresh_token=1//abcd1234 Bearer secret123";
        let (redacted, count) = redact_sensitive_with_accounts(primary, &cfg, &accts);
        assert_eq!(count, 3);
        assert!(!redacted.contains("=abc"));
        assert!(!redacted.contains("1//abcd1234"));
        assert!(!redacted.contains("secret123"));
        assert!(redacted.contains("ğüşöçıİ 🚀"));

        // Sweep multi-byte UTF-8 sequences at every byte offset 0..=16 before secrets
        for pad in 0..=16 {
            let prefix = " ".repeat(pad);
            let probe = format!(
                "{prefix}—ğüşöçıİ🚀 Bearer tok{pad} ?code=cd{pad}&refresh_token=rt{pad} \"access_token\":\"at{pad}\" \"\"\\\"client_secret\\\":\\\"cs{pad}\\\" alice@example.org /home/user{pad}/x C:\\Users\\win{pad}\\y"
            );
            let (out, c) = redact_sensitive_with_accounts(&probe, &cfg, &accts);
            assert!(c >= 7, "expected >= 7 redactions at pad={pad}, got {c}");
            assert!(!out.contains(&format!("tok{pad}")));
            assert!(!out.contains(&format!("cd{pad}")));
            assert!(!out.contains(&format!("rt{pad}")));
            assert!(!out.contains(&format!("at{pad}")));
            assert!(!out.contains(&format!("cs{pad}")));
            assert!(!out.contains("alice@example.org"));
            assert!(!out.contains(&format!("user{pad}")));
            assert!(!out.contains(&format!("win{pad}")));
        }
    }

    #[tokio::test]
    async fn diag_backslash_escaped_json_in_log_string() {
        use crate::state::LogLevel;

        let state = AppState::new(AppConfig::default());
        state
            .push_log(
                None,
                LogLevel::Info,
                r#"Body: "{\"refresh_token\":\"escaped_log_rt\",\"client_secret\":\"escaped_log_cs\"}""#,
            )
            .await;
        state
            .push_log(
                None,
                LogLevel::Info,
                r#"Spaced: "{ \"access_token\" : \"escaped_log_at\" , \"code_verifier\" : \"val\\\"with\\\\slash\" }""#,
            )
            .await;

        for fmt in [
            DiagnosticFormat::Log,
            DiagnosticFormat::Markdown,
            DiagnosticFormat::Json,
        ] {
            let export = build_diagnostic_export(&state, fmt, None).await;
            assert!(
                export.redacted_count >= 4,
                "expected >= 4 redactions for {fmt:?}, got {}",
                export.redacted_count
            );
            assert!(!export.content.contains("escaped_log_rt"));
            assert!(!export.content.contains("escaped_log_cs"));
            assert!(!export.content.contains("escaped_log_at"));
            assert!(!export.content.contains("with\\\\slash"));
            if fmt == DiagnosticFormat::Json {
                let parsed: serde_json::Value = serde_json::from_str(&export.content)
                    .expect("Json export with escaped JSON logs must be valid JSON");
                assert_eq!(
                    parsed["logs"][0]["message"],
                    r#"Body: "{\"refresh_token\":\"<REDACTED_REFRESH_TOKEN>\",\"client_secret\":\"<REDACTED_CLIENT_SECRET>\"}""#
                );
                assert_eq!(
                    parsed["logs"][1]["message"],
                    r#"Spaced: "{ \"access_token\" : \"<REDACTED_ACCESS_TOKEN>\" , \"code_verifier\" : \"<REDACTED>\" }""#
                );
            }
        }
    }

    #[test]
    fn redact_json_value_redacts_arrays_under_secret_keys() {
        let cfg = AppConfig::default();
        let mut val = json!({
            "refresh_token": ["opaque1", ["nested_opaque2"], "<REDACTED_REFRESH_TOKEN>"],
            "token": ["short", "long_opaque_token_12345"],
            "safe_array": ["hello", "Bearer innerSecret99"]
        });
        let count = redact_json_value(&mut val, &cfg, &[]);
        assert_eq!(count, 4);
        assert_eq!(val["refresh_token"][0], "<REDACTED_REFRESH_TOKEN>");
        assert_eq!(val["refresh_token"][1][0], "<REDACTED_REFRESH_TOKEN>");
        assert_eq!(val["refresh_token"][2], "<REDACTED_REFRESH_TOKEN>");
        assert_eq!(val["token"][0], "short");
        assert_eq!(val["token"][1], "<REDACTED>");
        assert_eq!(val["safe_array"][0], "hello");
        assert_eq!(val["safe_array"][1], "Bearer <REDACTED>");
    }

    #[test]
    fn redacts_sk_colab_tokens_and_x_api_key_json_fields() {
        let cfg = AppConfig::default();
        let sample = concat!(
            "Using key sk-colab-1234567890abcdef and header ",
            r#"{"x-api-key":"another-secret-val"}"#,
        );
        let (redacted, count) = redact_sensitive(sample, &cfg);
        assert_eq!(count, 2);
        assert!(!redacted.contains("sk-colab-1234567890abcdef"));
        assert!(!redacted.contains("another-secret-val"));
        assert!(redacted.contains("<REDACTED_API_KEY>"));
    }

    #[test]
    fn worker_token_prefix_is_redacted() {
        let token = format!("bwt-{}", "0123456789abcdef".repeat(4));
        let sample = format!("Authorization header value {token} in a log; short bwt-12ab stays");
        let (redacted, count) = redact_sensitive(&sample, &AppConfig::default());
        assert!(!redacted.contains(&token), "{redacted}");
        assert!(redacted.contains("<REDACTED_WORKER_TOKEN>"), "{redacted}");
        assert!(
            redacted.contains("bwt-12ab"),
            "short values are not tokens: {redacted}"
        );
        assert!(count >= 1);
    }

    #[tokio::test]
    async fn diagnostic_exports_never_contain_the_blender_key_or_worker_token() {
        use crate::state::{LogLevel, WorkerToken};
        // Hand-edited key and a token without the bwt- prefix: only exact matching catches them.
        let key = "blenderkey-handedited-7f3a9c";
        let state = AppState::new_with_blender_key(AppConfig::default(), key.to_string());
        let token = "worker-secret-not-prefixed-123";
        state.set_blender_worker_token(Some(WorkerToken::from_string(token.to_string())));
        let prefixed = format!("bwt-{}", "ab".repeat(32));
        let leak = format!("key={key} token={token} other={prefixed}");
        state
            .services
            .write()
            .await
            .get_mut(&ServiceId::Blender)
            .unwrap()
            .error_message = Some(leak.clone());
        state
            .push_log(Some(ServiceId::Blender), LogLevel::Warn, leak.clone())
            .await;

        for format in [
            DiagnosticFormat::Log,
            DiagnosticFormat::Json,
            DiagnosticFormat::Markdown,
        ] {
            let export = build_diagnostic_export(&state, format, None).await;
            for secret in [key, token, prefixed.as_str()] {
                assert!(
                    !export.content.contains(secret),
                    "{format:?} export leaks {secret}:\n{}",
                    export.content
                );
            }
            if format == DiagnosticFormat::Json {
                serde_json::from_str::<serde_json::Value>(&export.content)
                    .expect("JSON export stays valid after redaction");
            }
        }
    }
}
