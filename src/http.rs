//! Blocking, bounded HTTP with explicit redirect trust and no credential handling.
//! A redirected location that returns 401 or 403 is abandoned. The original URL
//! is requested once more. That rejected location is not requested again, even
//! when the refreshed request redirects to it. A 401 or 403 is classified before
//! content encoding. A body that may be stored must use identity encoding,
//! matched in any letter case.
use crate::{Error, Result};
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use url::Url;

pub struct Http {
    payload_read: AtomicU64,
    agent: ureq::Agent,
    // A private loopback scope is used only by this crate's hermetic tests.
    test_origin: Option<String>,
}

#[cfg(test)]
impl Default for Http {
    fn default() -> Self {
        Self {
            agent: crate::network::agent(None, 60),
            payload_read: AtomicU64::new(0),
            test_origin: None,
        }
    }
}

impl Http {
    pub(crate) fn routed(proxy: Option<&str>) -> Result<Self> {
        Ok(Self {
            agent: crate::network::agent(crate::network::route(proxy)?, 60),
            payload_read: AtomicU64::new(0),
            test_origin: None,
        })
    }

    // Share connection pooling and route policy, never the byte counter. Each
    // segment attempt has its own scope even when callers share an Http.
    pub(crate) fn segment_scope(&self) -> Self {
        Self {
            agent: self.agent.clone(),
            payload_read: AtomicU64::new(0),
            test_origin: self.test_origin.clone(),
        }
    }

    pub(crate) fn record_read(&self, bytes: usize) {
        self.payload_read.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub(crate) fn payload_read(&self) -> u64 {
        self.payload_read.load(Ordering::Relaxed)
    }

    pub fn get(&self, url: &Url, limit: u64) -> Result<Vec<u8>> {
        self.get_with_link(url, limit, false).map(|(body, _)| body)
    }

    pub(crate) fn get_with_link(
        &self,
        url: &Url,
        limit: u64,
        report_rate_limit: bool,
    ) -> Result<(Vec<u8>, Option<String>)> {
        let mut response = self.open(url, None).map_err(source_status_for_rejected)?;
        let status = response.status().as_u16();
        if report_rate_limit && status == 429 {
            return Err(Error::with_retry_after(
                "source_rate_limited",
                "source returned HTTP 429",
                parse_retry_after_seconds(response.headers()),
            ));
        }
        if status != 200 {
            return Err(Error::new(
                "source_status",
                format!("source returned HTTP {status}"),
            ));
        }
        let links: Vec<&str> = response
            .headers()
            .get_all("link")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect();
        let link = (!links.is_empty()).then(|| links.join(", "));
        let body = read_body(&mut response, limit)?;
        Ok((body, link))
    }

    /// Observe only the publisher response. Never follow a redirect to a payload.
    pub(crate) fn publisher_head(&self, url: &Url) -> Result<ureq::http::Response<ureq::Body>> {
        validate_url(url, None)?;
        #[cfg(test)]
        let url = &Url::parse(self.test_origin.as_deref().expect("HEAD fixture required"))
            .unwrap()
            .join(url.path())
            .unwrap();
        crate::network::announce(&self.agent, url);
        self.agent
            .head(url.as_str())
            .header("Accept-Encoding", "identity")
            .call()
            .map_err(|_| {
                Error::new(
                    "source_unavailable",
                    "Publisher metadata request failed. Keep the previous observation.",
                )
            })
    }

    pub(crate) fn open(
        &self,
        url: &Url,
        range: Option<(u64, u64)>,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        let mut current = url.clone();
        let mut redirects = 0u8;
        let mut refreshed = false;
        let mut rejected: Option<Url> = None;
        loop {
            validate_url(&current, self.test_origin.as_deref())?;
            crate::network::announce(&self.agent, &current);
            let mut request = self.agent.get(current.as_str());
            if let Some((start, end)) = range {
                // CloudFront can answer Range plus Accept-Encoding with HTTP 200.
                // Omit the header. The caller rejects any status other than 206
                // when this range is not the whole fresh file.
                request = request.header("Range", format!("bytes={start}-{end}"));
            } else {
                request = request.header("Accept-Encoding", "identity");
            }
            let response = request.call().map_err(|_| {
                Error::new(
                    "source_unavailable",
                    "HTTP request failed; URL details withheld",
                )
            })?;
            let status = response.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if redirects == 5 {
                    return Err(Error::new(
                        "redirect_limit",
                        "source exceeded redirect limit",
                    ));
                }
                let mut locations = response.headers().get_all("location").iter();
                let (Some(first_location), None) = (locations.next(), locations.next()) else {
                    return Err(Error::new(
                        "invalid_redirect",
                        "redirect has no valid Location header",
                    ));
                };
                let location = first_location.to_str().map_err(|_| {
                    Error::new("invalid_redirect", "redirect has no valid Location header")
                })?;
                let next = current
                    .join(location)
                    .map_err(|_| Error::new("invalid_redirect", "invalid redirect destination"))?;
                if rejected.as_ref().is_some_and(|seen| seen == &next) {
                    return Err(rejected_redirect());
                }
                current = next;
                redirects += 1;
                continue;
            }
            // A rejected redirect location is not retried. One new request goes
            // back to the caller's original URL so a signed query is not reused.
            // Classify this status before content encoding so a compressed
            // error page remains a rejection.
            if matches!(status, 401 | 403) && &current != url && !refreshed {
                rejected = Some(current.clone());
                refreshed = true;
                redirects = 0;
                current = url.clone();
                continue;
            }
            // Classify auth, rate-limit, and transient server statuses before
            // content encoding so compressed error pages stay accurately typed.
            if matches!(status, 401 | 403 | 408 | 429 | 500 | 502 | 503 | 504) {
                return Ok(response);
            }
            if response
                .headers()
                .get_all("content-encoding")
                .iter()
                .any(|value| !identity_encoding(value))
            {
                return Err(Error::new(
                    "unexpected_encoding",
                    "encoded responses cannot provide exact file bytes",
                ));
            }
            return Ok(response);
        }
    }

    pub(crate) fn buffer_sizes(&self) -> (usize, usize) {
        (
            self.agent.config().input_buffer_size(),
            self.agent.config().output_buffer_size(),
        )
    }

    #[cfg(test)]
    pub(crate) fn fixture(origin: &str) -> Self {
        Self {
            payload_read: AtomicU64::new(0),
            test_origin: Some(origin.to_owned()),
            ..Self::default()
        }
    }
}

pub(crate) fn read_body(
    response: &mut ureq::http::Response<ureq::Body>,
    limit: u64,
) -> Result<Vec<u8>> {
    let bound = limit
        .checked_add(1)
        .ok_or_else(|| Error::new("invalid_limit", "HTTP byte limit is too large"))?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(bound)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::new("source_read_failed", "HTTP body was interrupted"))?;
    if bytes.len() as u64 > limit {
        return Err(Error::new(
            "metadata_too_large",
            "source exceeds metadata byte limit",
        ));
    }
    Ok(bytes)
}

pub(crate) fn rejected_redirect() -> Error {
    Error::new(
        "rejected_redirect",
        "a rejected redirect location was not requested again",
    )
}

pub(crate) fn source_status_for_rejected(error: Error) -> Error {
    if error.code == "rejected_redirect" {
        Error::new(
            "source_status",
            "a rejected redirect location was not requested again",
        )
    } else {
        error
    }
}

pub(crate) const MAX_RETRY_AFTER_SECONDS: u64 = 3_600;

/// Parse a bounded retry delay from IETF `RateLimit` (`t=<secs>`) or HTTP
/// `Retry-After` (delta-seconds), capped at `MAX_RETRY_AFTER_SECONDS`.
pub(crate) fn parse_retry_after_seconds(headers: &ureq::http::HeaderMap) -> Option<u64> {
    for value in headers.get_all("ratelimit").iter() {
        if let Ok(text) = value.to_str() {
            for item in text.split(',') {
                for part in item.split(';') {
                    let trimmed = part.trim();
                    if let Some(raw) = trimmed.strip_prefix("t=")
                        && let Ok(secs) = raw.trim().parse::<u64>()
                    {
                        return Some(secs.min(MAX_RETRY_AFTER_SECONDS));
                    }
                }
            }
        }
    }
    for value in headers.get_all("retry-after").iter() {
        if let Ok(text) = value.to_str()
            && let Ok(secs) = text.trim().parse::<u64>()
        {
            return Some(secs.min(MAX_RETRY_AFTER_SECONDS));
        }
    }
    None
}

fn identity_encoding(value: &ureq::http::HeaderValue) -> bool {
    value.to_str().is_ok_and(|text| {
        !text.is_empty()
            && text
                .split(',')
                .all(|part| part.trim().eq_ignore_ascii_case("identity"))
    })
}

pub(crate) fn trusted_hub_link(value: &str) -> bool {
    Url::parse(value).is_ok_and(|url| validate_url(&url, None).is_ok())
}

fn validate_url(url: &Url, test_origin: Option<&str>) -> Result<()> {
    let fixture = test_origin.is_some_and(|origin| url.origin().ascii_serialization() == origin);
    let host = url.host_str().unwrap_or_default();
    let trusted_host = host == "huggingface.co"
        || host.ends_with(".huggingface.co")
        || host == "hf.co"
        || host.ends_with(".hf.co");
    if (!fixture && (url.scheme() != "https" || !trusted_host || url.port().is_some()))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::new(
            "untrusted_url",
            "source or redirect is outside the allowed HTTPS hub origins",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod privacy {
    use super::*;
    use crate::fixture::{Server, response};
    use std::{net::TcpListener, process::Command};

    const CASE: &str = "MODELPREPPER_TEST_PROXY_CASE";
    const TEST: &str = "http::privacy::process_routes_cannot_bypass_proxy_or_leak_query";

    #[test]
    fn process_routes_cannot_bypass_proxy_or_leak_query() {
        // Change only a child environment. Other tests can use the shared client
        // concurrently, and Windows treats environment key case differently.
        if let Ok(case) = std::env::var(CASE) {
            exercise(&case);
            println!("route checked");
            return;
        }
        for case in ["explicit", "https", "all", "invalid", "local"] {
            let mut child = Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", TEST, "--nocapture"]).env(CASE, case);
            for key in ["HTTPS_PROXY", "ALL_PROXY", "HTTP_PROXY", "NO_PROXY"] {
                child.env_remove(key).env_remove(key.to_ascii_lowercase());
            }
            let unused = TcpListener::bind("127.0.0.1:0").unwrap();
            let decoy = format!("http://{}", unused.local_addr().unwrap());
            child.env("HTTP_PROXY", &decoy).env("ALL_PROXY", &decoy);
            if case != "local" {
                child.env("NO_PROXY", "*");
            }
            let proxy = match case {
                "https" | "all" => {
                    let server = rejecting_proxy();
                    let key = if case == "https" {
                        "HTTPS_PROXY"
                    } else {
                        "ALL_PROXY"
                    };
                    child.env(key, &server.origin);
                    Some(server)
                }
                _ => {
                    child.env("HTTPS_PROXY", "http://user:private-proxy@127.0.0.1");
                    None
                }
            };
            let output = child.output().unwrap();
            assert!(output.status.success(), "{case}: {output:?}");
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("route checked"),
                "missing child test for {case}"
            );
            if let Some(proxy) = proxy {
                check_tunnel(proxy);
            }
            assert_unused(unused);
        }
    }

    fn rejecting_proxy() -> Server {
        Server::new(vec![response(
            407,
            "Proxy-Authenticate: Basic realm=\"private-realm\"\r\n",
            b"private-body",
        )])
    }

    fn check_tunnel(proxy: Server) {
        let requests = proxy.finish();
        let request = requests[0].to_ascii_lowercase();
        assert!(request.starts_with("connect 127.0.0.1:"));
        for forbidden in ["private-", "authorization:", "cookie:", "referer:"] {
            assert!(!request.contains(forbidden), "{request}");
        }
    }

    fn assert_unused(listener: TcpListener) {
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    fn exercise(case: &str) {
        if case == "local" {
            // The loopback-only explanation client explicitly disables proxy
            // discovery even when HTTP_PROXY and ALL_PROXY are populated.
            let local = Server::new(vec![response(200, "", b"local")]);
            let response = crate::network::agent(None, 3)
                .get(&local.origin)
                .call()
                .unwrap();
            assert_eq!(response.status(), 200);
            assert!(local.finish()[0].starts_with("GET / "));
            return;
        }
        if case == "invalid" {
            let Err(error) = Http::routed(None) else {
                panic!("invalid first proxy was ignored")
            };
            assert_eq!(error.code, "invalid_proxy");
            assert!(!error.to_string().contains("private-"));
            return;
        }
        let explicit = (case == "explicit").then(rejecting_proxy);
        let destination = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("https://{}", destination.local_addr().unwrap());
        let url = Url::parse(&format!("{origin}/private-path?sig=private-signature")).unwrap();
        let mut http = Http::routed(explicit.as_ref().map(|p| p.origin.as_str())).unwrap();
        http.test_origin = Some(origin);
        let error = http.segment_scope().open(&url, Some((0, 1))).unwrap_err();
        assert_eq!(error.code, "source_unavailable");
        assert!(!error.to_string().contains("private-"));
        assert!(!error.to_string().contains("127.0.0.1"));
        if let Some(proxy) = explicit {
            check_tunnel(proxy);
        }
        assert_unused(destination);
    }

    #[test]
    fn redirect_and_later_requests_do_not_replay_server_tracking_state() {
        let server = Server::new(vec![
            response(
                302,
                "Location: /file\r\nSet-Cookie: id=private-token; Path=/\r\n",
                b"",
            ),
            response(200, "Set-Cookie: id=second-token; Path=/\r\n", b"ok"),
            response(200, "", b"ok"),
        ]);
        let client = Http::fixture(&server.origin);
        let origin = Url::parse(&server.origin).unwrap();
        client
            .get(&origin.join("start?sig=private-query").unwrap(), 2)
            .unwrap();
        client
            .segment_scope()
            .get(&origin.join("later").unwrap(), 2)
            .unwrap();
        let requests = server.finish();
        assert!(requests[0].contains("sig=private-query"));
        for request in &requests[1..] {
            let headers = request.to_ascii_lowercase();
            for private in [
                "cookie:",
                "referer:",
                "authorization:",
                "private-query",
                "token",
            ] {
                assert!(!headers.contains(private), "{request}");
            }
        }
    }
}
