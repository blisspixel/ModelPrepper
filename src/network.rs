//! Shared publisher and release routing. Never let an invalid setting or a
//! NO_PROXY exception silently turn a private route into a direct request.
use crate::{
    Error, Result,
    buffers::{TLS_INPUT_BYTES, TLS_OUTPUT_BYTES},
};
use std::{ffi::OsString, time::Duration};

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
    match route(explicit) {
        Ok(None) => "direct",
        Ok(Some(p)) if p.protocol() == ureq::ProxyProtocol::Socks5h => "socks5h",
        Ok(Some(_)) => "proxy",
        Err(_) => "blocked",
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
