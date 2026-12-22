//! The two cookies a browser holds: the session, and the mark of a browser
//! the account has signed in from before (see `throttle`). Both HttpOnly
//! and SameSite=Strict; Secure, with the `__Host-` name browsers then hold
//! to it, when the server is configured as reached over https.

use axum::http::{header, HeaderMap, HeaderValue};

pub const SESSION: &str = "reviewer_session";
pub const DEVICE: &str = "reviewer_device";

fn full_name(name: &str, secure: bool) -> String {
    if secure {
        format!("__Host-{name}")
    } else {
        name.to_string()
    }
}

/// The cookie's value, when it has the only shape we give one (64 hex digits).
pub fn read(headers: &HeaderMap, name: &str, secure: bool) -> Option<String> {
    let name = full_name(name, secure);
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(n, v)| *n == name && v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|(_, v)| v.to_string())
}

/// `Set-Cookie`; `max_age_secs` 0 removes it.
pub fn set(name: &str, value: &str, max_age_secs: i64, secure: bool) -> HeaderValue {
    let text = format!("{}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age_secs}{}", full_name(name, secure), if secure { "; Secure" } else { "" });
    // Only hex and our own words: always a valid header.
    HeaderValue::from_str(&text).unwrap_or_else(|_| HeaderValue::from_static(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cookie_is_closed_to_scripts_and_other_sites() {
        let v = "ab".repeat(32);
        assert_eq!(set(SESSION, &v, 60, false).to_str().unwrap(), format!("reviewer_session={v}; Path=/; HttpOnly; SameSite=Strict; Max-Age=60"));
        assert_eq!(set(SESSION, &v, 60, true).to_str().unwrap(), format!("__Host-reviewer_session={v}; Path=/; HttpOnly; SameSite=Strict; Max-Age=60; Secure"));
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_str(&format!("a=b; reviewer_session={v}; c")).unwrap());
        assert_eq!(read(&h, SESSION, false), Some(v.clone()));
        // Over https only the name a browser holds to it counts.
        assert_eq!(read(&h, SESSION, true), None);
        h.insert(header::COOKIE, HeaderValue::from_static("reviewer_session=short"));
        assert_eq!(read(&h, SESSION, false), None);
    }
}
