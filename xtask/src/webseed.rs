//! Feed the headless drill from a real torrent client inside its
//! loopback-only sandbox. `scripts/test-headless-linux.sh` runs this.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha1::{Digest, Sha1};

use crate::{Result, io};

const PAYLOAD: &[u8] = b"synthetic intake\n";

/// Single-file v1 torrent whose one piece covers the payload, seeded by `url`.
pub fn torrent(url: &str) -> Vec<u8> {
    let piece = Sha1::digest(PAYLOAD);
    let mut info = b"d6:lengthi17e4:name11:weights.txt12:piece lengthi16384e6:pieces20:".to_vec();
    info.extend_from_slice(&piece);
    info.extend_from_slice(b"7:privatei1ee");
    let mut out = b"d4:info".to_vec();
    out.extend_from_slice(&info);
    out.extend_from_slice(format!("8:url-list{}:{url}e", url.len()).as_bytes());
    out
}

fn interfaces() -> Result<Vec<String>> {
    let table = fs::read_to_string("/proc/net/dev").map_err(io("/proc/net/dev"))?;
    Ok(table
        .lines()
        .skip(2)
        .filter_map(|line| line.split(':').next())
        .map(|name| name.trim().to_owned())
        .collect())
}

pub fn main() -> Result<()> {
    if interfaces()? != ["lo"] {
        return Err("run through test-headless-linux.sh in its private network namespace".into());
    }
    let incoming = Path::new("/incoming");
    let occupied = fs::read_dir(incoming)
        .map_err(io("/incoming"))?
        .next()
        .is_some();
    if occupied
        || ["/state", "/primary", "/backup"]
            .iter()
            .any(|p| Path::new(p).exists())
    {
        return Err("expected only the empty intake directory".into());
    }
    let listener = TcpListener::bind("127.0.0.1:0").map_err(io("web seed"))?;
    listener.set_nonblocking(true).map_err(io("web seed"))?;
    let url = format!(
        "http://127.0.0.1:{}/weights.txt",
        listener.local_addr().map_err(io("web seed"))?.port()
    );
    let metainfo = Path::new("/tmp/intake.torrent");
    fs::write(metainfo, torrent(&url)).map_err(io("torrent"))?;
    let served = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let server = {
        let (served, stop) = (served.clone(), stop.clone());
        std::thread::spawn(move || serve(&listener, &served, &stop))
    };
    let result = crate::run::capture(
        Command::new("/aria2c")
            .args([
                "--no-conf=true",
                "--dir=/incoming",
                "--enable-color=false",
                "--seed-time=0",
                "--enable-dht=false",
                "--enable-dht6=false",
                "--enable-peer-exchange=false",
                "--bt-enable-lpd=false",
                "--bt-exclude-tracker=*",
                "--file-allocation=none",
                "--summary-interval=0",
            ])
            .arg(metainfo)
            .current_dir("/tmp"),
        Duration::from_secs(20),
    );
    stop.store(true, Ordering::SeqCst);
    let _ = server.join();
    let output = result?;
    if !output.ok() {
        return Err(format!("aria2c failed: {}{}", output.stdout, output.stderr));
    }
    if !served.load(Ordering::SeqCst) {
        return Err("client never requested the fixture from its web seed".into());
    }
    let names: Vec<_> = fs::read_dir(incoming)
        .map_err(io("/incoming"))?
        .filter_map(|entry| entry.ok().map(|entry| entry.file_name()))
        .collect();
    if names != ["weights.txt"]
        || fs::read(incoming.join("weights.txt")).ok().as_deref() != Some(PAYLOAD)
    {
        return Err("client did not leave exactly one complete, matching file".into());
    }
    Ok(())
}

/// HTTP/1.0: one response per connection, then close.
fn serve(listener: &TcpListener, served: &AtomicBool, stop: &AtomicBool) {
    while !stop.load(Ordering::SeqCst) {
        let Ok((mut stream, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut request = Vec::new();
        let mut buffer = [0u8; 1024];
        while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < 16_384 {
            match stream.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => request.extend_from_slice(&buffer[..read]),
            }
        }
        let text = String::from_utf8_lossy(&request);
        let path = text.split_whitespace().nth(1).unwrap_or_default();
        if path == "/weights.txt" {
            let head = format!(
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n",
                PAYLOAD.len()
            );
            if stream
                .write_all(head.as_bytes())
                .and_then(|()| stream.write_all(PAYLOAD))
                .is_ok()
            {
                served.store(true, Ordering::SeqCst);
            }
        } else {
            let _ = stream.write_all(b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_torrent_names_one_piece_and_its_web_seed() {
        let bytes = torrent("http://127.0.0.1:9/weights.txt");
        assert!(bytes.starts_with(b"d4:infod6:lengthi17e4:name11:weights.txt"));
        assert!(bytes.ends_with(b"8:url-list30:http://127.0.0.1:9/weights.txte"));
        assert_eq!(bytes.len(), 7 + 66 + 20 + 13 + 13 + 30 + 1);
    }
}
