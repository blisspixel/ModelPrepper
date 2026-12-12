//! Shared publisher and release routing. Never let an invalid setting or a
//! NO_PROXY exception silently turn a private route into a direct request.
use crate::{
    Error, Result,
    buffers::{TLS_INPUT_BYTES, TLS_OUTPUT_BYTES},
};
use std::{cell::RefCell, collections::BTreeSet, ffi::OsString, io::Write, time::Duration};
use url::Url;

fn invalid() -> Error {
    Error::new(
        "invalid_proxy",
        "Use an HTTP, HTTPS or socks5h proxy URL without credentials, path, query or fragment. No direct connection was attempted.",
    )
}

fn parse(raw: &str) -> Result<ureq::Proxy> {
    let (_, authority) = raw.split_once("://").ok_or_else(invalid)?;
    if authority
        .strip_suffix('/')
        .unwrap_or(authority)
        .contains('/')
    {
        return Err(invalid());
    }
    let url = url::Url::parse(raw).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https" | "socks5h")
        || url.host().is_none()
        || url.port() == Some(0)
        || !url.username().is_empty()
        || url.password().is_some()
        || !matches!(url.path(), "" | "/")
        || url.query().is_some()
        || url.fragment().is_some()
        || raw.contains(['@', '\\'])
        || raw.chars().any(char::is_whitespace)
    {
        return Err(invalid());
    }
    let proxy = ureq::Proxy::new(url.as_str()).map_err(|_| invalid())?;
    if proxy.resolve_target() {
        return Err(invalid());
    }
    Ok(proxy)
}

fn choose(
    explicit: Option<&str>,
    variable: impl Fn(&str) -> Option<OsString>,
) -> Result<Option<ureq::Proxy>> {
    if let Some(raw) = explicit {
        return parse(raw).map(Some);
    }
    for key in [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Some(value) = variable(key).filter(|v| !v.is_empty()) {
            return parse(value.to_str().ok_or_else(invalid)?).map(Some);
        }
    }
    Ok(None)
}

pub(crate) fn route(explicit: Option<&str>) -> Result<Option<ureq::Proxy>> {
    choose(explicit, |key| std::env::var_os(key))
}

pub(crate) fn label(explicit: Option<&str>) -> &'static str {
    route(explicit)
        .as_ref()
        .map_or("blocked", |proxy| route_label(proxy.as_ref()))
}

fn route_label(proxy: Option<&ureq::Proxy>) -> &'static str {
    match proxy {
        None => "direct",
        Some(p) if p.protocol() == ureq::ProxyProtocol::Socks5h => "socks5h",
        Some(_) => "proxy",
    }
}

// Only interactive CLI calls opt in. A scoped list prevents range requests
// from repeating the same notice while keeping separate CLI calls independent.
type Destinations = BTreeSet<(&'static str, String)>;
thread_local! {
    static NOTICES: RefCell<Option<Destinations>> = const { RefCell::new(None) };
}

pub(crate) struct Notices(Option<Destinations>);

impl Notices {
    pub(crate) fn begin(enabled: bool) -> Self {
        Self(NOTICES.replace(enabled.then(Destinations::new)))
    }
}

impl Drop for Notices {
    fn drop(&mut self) {
        NOTICES.replace(self.0.take());
    }
}

fn notice(agent: &ureq::Agent, url: &Url) -> Option<String> {
    NOTICES.with_borrow_mut(|state| {
        let seen = state.as_mut()?;
        let route = route_label(agent.config().proxy());
        let host = url.host_str()?;
        seen.insert((route, host.to_owned()))
            .then(|| format!("Connecting to {host} ({route})"))
    })
}

/// Called after URL validation and before sending the request or following a redirect.
pub(crate) fn announce(agent: &ureq::Agent, url: &Url) {
    if let Some(line) = notice(agent, url) {
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }
}

pub(crate) fn agent(proxy: Option<ureq::Proxy>, seconds: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(proxy)
        .user_agent("ModelPrepper")
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(seconds)))
        .input_buffer_size(TLS_INPUT_BYTES)
        .output_buffer_size(TLS_OUTPUT_BYTES)
        // Ranged reads omit Accept-Encoding. Other reads set identity explicitly.
        .accept_encoding("")
        .build()
        .new_agent()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn notices_are_scoped_and_disclose_only_destination_and_route() {
        let direct = agent(None, 5);
        let proxy = agent(Some(parse("socks5h://private.invalid:9050").unwrap()), 5);
        let url = Url::parse("https://github.com/private/model?signature=secret").unwrap();
        assert_eq!(notice(&direct, &url), None);
        {
            let _scope = Notices::begin(true);
            assert_eq!(
                notice(&direct, &url).as_deref(),
                Some("Connecting to github.com (direct)")
            );
            assert_eq!(notice(&direct, &url), None);
            assert_eq!(
                notice(&proxy, &url).as_deref(),
                Some("Connecting to github.com (socks5h)")
            );
            let redirect =
                Url::parse("https://release-assets.githubusercontent.com/file?secret").unwrap();
            assert_eq!(
                notice(&proxy, &redirect).as_deref(),
                Some("Connecting to release-assets.githubusercontent.com (socks5h)")
            );
        }
        assert_eq!(notice(&proxy, &url), None);
    }

    #[test]
    fn explicit_route_wins_and_invalid_values_never_fall_through() {
        let env = |key: &str| match key {
            "HTTPS_PROXY" => Some("http://primary.invalid:8000".into()),
            "ALL_PROXY" => Some("http://secondary.invalid:9000".into()),
            "NO_PROXY" => Some("*".into()),
            _ => None,
        };
        assert!(choose(None, |_| None).unwrap().is_none());
        let p = choose(None, env).unwrap().unwrap();
        assert_eq!(p.host(), "primary.invalid");
        assert!(!p.is_no_proxy(&"https://example.invalid/".parse().unwrap()));
        let p = choose(Some("socks5h://127.0.0.1:9050"), env)
            .unwrap()
            .unwrap();
        assert_eq!(p.port(), 9050);
        assert!(!p.resolve_target());
        for bad in [
            "",
            "https://private:secret@host",
            "http://secret:0",
            "http://secret/path",
            "http://secret/?key=1",
            "socks5://secret:9050",
            "ftp://secret",
            "not a proxy",
        ] {
            let error = choose(Some(bad), env).unwrap_err();
            assert_eq!(error.code, "invalid_proxy");
            assert!(!error.to_string().contains("secret"));
        }
        assert!(
            choose(None, |key| if key == "HTTPS_PROXY" {
                Some("invalid".into())
            } else {
                env(key)
            })
            .is_err()
        );
    }

    #[test]
    fn socks5h_passes_the_hostname_to_the_proxy() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = parse(&format!("socks5h://{}", listener.local_addr().unwrap())).unwrap();
        let client = std::thread::spawn(move || {
            agent(Some(proxy), 5)
                .get("https://example.invalid/")
                .call()
                .is_err()
        });
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut stream = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline
                        && !client.is_finished() =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("missing SOCKS connection: {e}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut hello = [0; 3];
        stream.read_exact(&mut hello).unwrap();
        assert_eq!(hello, [5, 1, 0]);
        stream.write_all(&[5, 0]).unwrap();
        let mut request = [0; 5];
        stream.read_exact(&mut request).unwrap();
        assert_eq!(request, [5, 1, 0, 3, 15]);
        let mut target = [0; 17];
        stream.read_exact(&mut target).unwrap();
        assert_eq!(&target[..15], b"example.invalid");
        assert_eq!(u16::from_be_bytes([target[15], target[16]]), 443);
        drop(stream);
        assert!(client.join().unwrap());
    }

    #[test]
    fn rejected_proxy_does_not_contact_the_destination() {
        let destination = TcpListener::bind("127.0.0.1:0").unwrap();
        destination.set_nonblocking(true).unwrap();
        let server = crate::fixture::Server::new(vec![crate::fixture::response(403, "", b"")]);
        let proxy = parse(&server.origin).unwrap();
        let target = destination.local_addr().unwrap();
        assert!(
            agent(Some(proxy), 3)
                .get(&format!("https://{target}/"))
                .call()
                .is_err()
        );
        let requests = server.finish();
        assert!(requests[0].starts_with(&format!("CONNECT {target} ")));
        assert_eq!(
            destination.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
