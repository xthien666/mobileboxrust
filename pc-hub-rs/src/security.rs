use axum::http::{HeaderMap, StatusCode};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_PIN_FAILS: u32 = 5;
const LOCKOUT_DURATION: Duration = Duration::from_secs(30);
const MAX_URL_LEN: usize = 2048;

#[link(name = "advapi32")]
extern "system" {
    fn SystemFunction036(random_buffer: *mut u8, random_buffer_length: u32) -> u8;
}

/// Generates a 128-bit cryptographically random hex token (per process boot) using Windows RtlGenRandom.
pub fn generate_boot_token() -> String {
    let mut bytes = [0u8; 16];
    let ok = unsafe { SystemFunction036(bytes.as_mut_ptr(), bytes.len() as u32) != 0 };
    if !ok {
        // Defensive fallback mixing monotonic/wall time and PID
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id() as u128;
        let mixed = nanos ^ (pid << 64) ^ 0xA5A5_5A5A_1357_9BDF_u128;
        bytes = mixed.to_le_bytes();
    }
    let mut hex = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{:02x}", b);
    }
    hex
}

/// Constant-time byte slice equality to prevent PIN/token timing side-channels.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = (a.len() ^ b.len()) as u8;
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let ba = if i < a.len() { a[i] } else { 0 };
        let bb = if i < b.len() { b[i] } else { 0 };
        diff |= ba ^ bb;
    }
    diff == 0
}

#[derive(Clone, Default)]
pub struct PinRateLimiter {
    inner: Arc<Mutex<HashMap<IpAddr, (u32, Option<Instant>)>>>,
}

impl PinRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_locked(&self, ip: IpAddr) -> bool {
        let Ok(mut map) = self.inner.lock() else {
            return false;
        };
        if let Some((fails, until)) = map.get(&ip).copied() {
            if let Some(deadline) = until {
                if Instant::now() < deadline {
                    return true;
                }
                // Lockout expired -> reset entry
                if fails >= MAX_PIN_FAILS {
                    map.remove(&ip);
                }
            }
        }
        false
    }

    pub fn record_failure(&self, ip: IpAddr) {
        let Ok(mut map) = self.inner.lock() else {
            return;
        };
        if map.len() > 256 {
            let now = Instant::now();
            map.retain(|_, (_, until)| until.map(|t| now < t).unwrap_or(false));
        }
        let entry = map.entry(ip).or_insert((0, None));
        entry.0 = entry.0.saturating_add(1);
        if entry.0 >= MAX_PIN_FAILS {
            entry.1 = Some(Instant::now() + LOCKOUT_DURATION);
        }
    }

    pub fn record_success(&self, ip: IpAddr) {
        if let Ok(mut map) = self.inner.lock() {
            map.remove(&ip);
        }
    }
}

/// Checks if an HTTP `Origin` header is allowed (blocks cross-origin browser CSRF against localhost/LAN).
pub fn is_allowed_origin(origin: &str, port: u16, lan_ip: &str) -> bool {
    let o = origin.trim().trim_end_matches('/');
    if o.is_empty() || o == "null" {
        return false;
    }
    if o.starts_with("chrome-extension://") {
        return true;
    }
    let allowed = [
        format!("http://127.0.0.1:{}", port),
        format!("http://localhost:{}", port),
        format!("http://[::1]:{}", port),
        format!("http://{}:{}", lan_ip, port),
    ];
    allowed.iter().any(|a| o.eq_ignore_ascii_case(a))
}

/// Unified request auth verifier for all `/api/*` endpoints.
/// - Loopback (`127.0.0.1` / `::1`, including USB `adb reverse`): allowed seamlessly unless a foreign `Origin` header is present (CSRF block).
/// - Non-loopback (LAN): requires `lan_enabled == true`, non-empty `lan_pin`, valid `Origin` (if present), rate-limit check, and constant-time PIN check.
pub fn verify_api_access(
    addr: SocketAddr,
    headers: &HeaderMap,
    query_pin: Option<&str>,
    lan_enabled: bool,
    lan_pin: &str,
    port: u16,
    lan_ip: &str,
    limiter: &PinRateLimiter,
) -> Result<(), StatusCode> {
    if let Some(origin) = headers.get("origin").and_then(|v| v.to_str().ok()) {
        if !is_allowed_origin(origin, port, lan_ip) {
            return Err(StatusCode::FORBIDDEN);
        }
    }

    if addr.ip().is_loopback() {
        return Ok(());
    }

    if !lan_enabled || lan_pin.is_empty() {
        return Err(StatusCode::FORBIDDEN);
    }

    if limiter.is_locked(addr.ip()) {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }

    let header_pin = headers
        .get("x-hub-pin")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim());
    let supplied = header_pin
        .filter(|s| !s.is_empty())
        .or_else(|| query_pin.map(|s| s.trim()))
        .unwrap_or("");

    if !supplied.is_empty() && ct_eq(supplied.as_bytes(), lan_pin.as_bytes()) {
        limiter.record_success(addr.ip());
        Ok(())
    } else {
        limiter.record_failure(addr.ip());
        Err(StatusCode::UNAUTHORIZED)
    }
}

/// Validates a per-boot WebSocket token in constant time.
pub fn verify_ws_token(supplied: Option<&str>, expected: &str) -> bool {
    let Some(tok) = supplied else {
        return false;
    };
    !expected.is_empty() && ct_eq(tok.trim().as_bytes(), expected.as_bytes())
}

/// Wraps an arbitrary string as a single inert POSIX shell argument (`'...'` with `'` escaped as `'\''`).
pub fn posix_shell_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Percent-encodes a query string safely for URLs (e.g., YouTube search).
pub fn url_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push('+'),
            other => {
                use std::fmt::Write;
                let _ = write!(&mut out, "%{:02X}", other);
            }
        }
    }
    out
}

/// Validates an HTTP(S) URL strictly before handing it to KVM or `adb shell am start`.
pub fn validate_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_LEN {
        return None;
    }
    let rest = if let Some(r) = trimmed.strip_prefix("https://") {
        r
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        r
    } else {
        return None;
    };
    if rest.is_empty() || rest.starts_with('/') {
        return None;
    }
    for ch in trimmed.chars() {
        if ch.is_control()
            || ch.is_whitespace()
            || matches!(ch, '`' | '$' | ';' | '|' | '<' | '>' | '\\' | '"' | '\'')
        {
            return None;
        }
    }
    Some(trimmed.to_string())
}

/// Sanitizes text for `adb shell input text` (spaces -> `%s`, safe ASCII subset only, caller still POSIX-quotes).
pub fn sanitize_adb_input_text(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > 1024 {
        return None;
    }
    let mut safe = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch == ' ' {
            safe.push_str("%s");
        } else if ch.is_ascii_alphanumeric() || "-_.:/?=&@#+,!()".contains(ch) {
            safe.push(ch);
        }
    }
    if safe.is_empty() {
        None
    } else {
        Some(safe)
    }
}

/// Validates an Android package name strictly (e.g., `com.google.android.youtube`).
pub fn is_valid_android_package(pkg: &str) -> bool {
    let p = pkg.trim();
    if p.len() < 3 || p.len() > 128 || !p.contains('.') {
        return false;
    }
    for seg in p.split('.') {
        if seg.is_empty() {
            return false;
        }
        let mut chars = seg.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if !(first.is_ascii_alphabetic() || first == '_') {
            return false;
        }
        if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return false;
        }
    }
    true
}

/// Validates and sanitizes a URL before sending over the line-based KVM TCP protocol (`L <url>\n`).
pub fn sanitize_kvm_url(raw: &str) -> Option<String> {
    if raw.contains('\r') || raw.contains('\n') || raw.contains('\0') {
        return None;
    }
    validate_http_url(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddrV4};

    #[test]
    fn test_ct_eq_behavior() {
        assert!(ct_eq(b"123456", b"123456"));
        assert!(!ct_eq(b"123456", b"123457"));
        assert!(!ct_eq(b"12345", b"123456"));
        assert!(!ct_eq(b"", b"a"));
        assert!(ct_eq(b"", b""));
    }

    #[test]
    fn test_boot_token_unique_hex() {
        let t1 = generate_boot_token();
        let t2 = generate_boot_token();
        assert_eq!(t1.len(), 32);
        assert_eq!(t2.len(), 32);
        assert!(t1.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(t1, t2);
    }

    #[test]
    fn test_rate_limiter_locks_after_five_failures() {
        let rl = PinRateLimiter::new();
        let ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50));
        for _ in 0..4 {
            rl.record_failure(ip);
            assert!(!rl.is_locked(ip));
        }
        rl.record_failure(ip);
        assert!(rl.is_locked(ip));
        rl.record_success(ip);
        assert!(!rl.is_locked(ip));
    }

    #[test]
    fn test_posix_shell_quote_escapes_metachars() {
        assert_eq!(posix_shell_quote("abc"), "'abc'");
        assert_eq!(posix_shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(
            posix_shell_quote("https://x.com/a?b=1&c=$(id);rm -rf /"),
            "'https://x.com/a?b=1&c=$(id);rm -rf /'"
        );
    }

    #[test]
    fn test_validate_http_url_blocks_injection() {
        assert_eq!(
            validate_http_url("https://www.youtube.com/watch?v=abc123&t=42s").as_deref(),
            Some("https://www.youtube.com/watch?v=abc123&t=42s")
        );
        assert!(validate_http_url("https://evil.com/;id").is_none());
        assert!(validate_http_url("https://evil.com/$(whoami)").is_none());
        assert!(validate_http_url("https://evil.com/`id`").is_none());
        assert!(validate_http_url("https://evil.com/a\nK 66").is_none());
        assert!(validate_http_url("javascript:alert(1)").is_none());
        assert!(validate_http_url("file:///etc/passwd").is_none());
        assert!(validate_http_url("https://a.com/with space").is_none());
    }

    #[test]
    fn test_sanitize_kvm_url_blocks_crlf() {
        assert!(sanitize_kvm_url("https://example.com\nK 66").is_none());
        assert!(sanitize_kvm_url("https://example.com\r\nR").is_none());
        assert_eq!(
            sanitize_kvm_url("https://m.youtube.com").as_deref(),
            Some("https://m.youtube.com")
        );
    }

    #[test]
    fn test_android_package_validation() {
        assert!(is_valid_android_package("com.google.android.youtube"));
        assert!(is_valid_android_package("com.pchub.kiosk"));
        assert!(!is_valid_android_package("com.evil;id"));
        assert!(!is_valid_android_package("com..evil"));
        assert!(!is_valid_android_package(".com.evil"));
        assert!(!is_valid_android_package("nodot"));
        assert!(!is_valid_android_package("com.1bad.pkg"));
    }

    #[test]
    fn test_api_access_loopback_and_lan() {
        let rl = PinRateLimiter::new();
        let lo = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 54321));
        let lan = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(192, 168, 0, 55), 54321));
        let empty_hdrs = HeaderMap::new();

        // Loopback succeeds without PIN
        assert!(verify_api_access(lo, &empty_hdrs, None, false, "", 8765, "192.168.0.102", &rl).is_ok());

        // Loopback with foreign Origin is rejected (CSRF protection)
        let mut evil_hdrs = HeaderMap::new();
        evil_hdrs.insert("origin", "https://evil.example".parse().unwrap());
        assert_eq!(
            verify_api_access(lo, &evil_hdrs, None, false, "", 8765, "192.168.0.102", &rl),
            Err(StatusCode::FORBIDDEN)
        );

        // LAN rejected when lan_enabled is false or PIN is empty
        assert_eq!(
            verify_api_access(lan, &empty_hdrs, None, false, "1234", 8765, "192.168.0.102", &rl),
            Err(StatusCode::FORBIDDEN)
        );
        assert_eq!(
            verify_api_access(lan, &empty_hdrs, None, true, "", 8765, "192.168.0.102", &rl),
            Err(StatusCode::FORBIDDEN)
        );

        // LAN succeeds only with exact PIN
        let mut pin_hdrs = HeaderMap::new();
        pin_hdrs.insert("x-hub-pin", "9988".parse().unwrap());
        assert!(verify_api_access(lan, &pin_hdrs, None, true, "9988", 8765, "192.168.0.102", &rl).is_ok());
        assert_eq!(
            verify_api_access(lan, &empty_hdrs, None, true, "9988", 8765, "192.168.0.102", &rl),
            Err(StatusCode::UNAUTHORIZED)
        );
    }
}
