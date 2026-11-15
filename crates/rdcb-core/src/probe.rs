// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! Probing of RustDesk servers.
//!
//! * hbbs answers a `TestNatRequest` on TCP 21116 with a `TestNatResponse`;
//!   when its config serial is newer than ours (we send 0) it also returns its
//!   configured rendezvous server list, which often reveals the public name.
//! * The OSS server has no key exchange, but it checks `licence_key` of a
//!   `PunchHoleRequest` before looking up the target ID. A random target ID
//!   therefore yields `LICENSE_MISMATCH` for a wrong key and `ID_NOT_EXIST`
//!   for a correct one. A wrong key leaves a warning in the server log.
//! * The API (Server Pro or compatible) answers `GET /api/login-options`.

use std::io::Read;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::profile::{split_host_port, DEFAULT_RELAY_PORT, DEFAULT_RENDEZVOUS_PORT};
use crate::wire::{self, *};
use crate::{Error, Result};

const PUNCH_HOLE_FAILURE_LICENSE_MISMATCH: u64 = 3;

/// Resolves `host[:port]` with a default port.
pub fn resolve(host: &str, default_port: u16) -> Result<SocketAddr> {
    let (h, p) = split_host_port(host.trim());
    let port = p.unwrap_or(default_port);
    (h, port)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| Error::Protocol(format!("cannot resolve {h}")))
}

fn connect(addr: SocketAddr, timeout: Duration) -> Result<TcpStream> {
    let s = TcpStream::connect_timeout(&addr, timeout)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    s.set_nodelay(true).ok();
    Ok(s)
}

/// Sends one RendezvousMessage and returns the first reply's top-level fields.
fn roundtrip(addr: SocketAddr, msg: &[u8], timeout: Duration) -> Result<Vec<u8>> {
    let mut s = connect(addr, timeout)?;
    wire::write_frame(&mut s, msg)?;
    wire::read_frame(&mut s)
}

#[derive(Debug, Clone, Serialize)]
pub struct RendezvousInfo {
    pub addr: String,
    pub rtt_ms: u64,
    /// Our source port as seen by the server.
    pub observed_port: u16,
    /// Rendezvous servers the server announces (may be empty).
    pub rendezvous_servers: Vec<String>,
}

/// Checks whether `host` runs hbbs.
pub fn probe_rendezvous(host: &str, timeout: Duration) -> Result<RendezvousInfo> {
    let addr = resolve(host, DEFAULT_RENDEZVOUS_PORT)?;
    probe_rendezvous_addr(addr, timeout)
}

pub fn probe_rendezvous_addr(addr: SocketAddr, timeout: Duration) -> Result<RendezvousInfo> {
    let start = Instant::now();
    // TestNatRequest { serial: 0 } is an empty message.
    let reply = roundtrip(addr, &rendezvous_message(RM_TEST_NAT_REQUEST, &[]), timeout)?;
    let rtt_ms = start.elapsed().as_millis() as u64;
    let top = parse_fields(&reply)?;
    let body = get_bytes_of(&top, RM_TEST_NAT_RESPONSE)
        .ok_or_else(|| Error::Protocol("no TestNatResponse".into()))?;
    let f = parse_fields(body)?;
    let observed_port = get_varint_of(&f, 1) as u16;
    let rendezvous_servers = match get_bytes_of(&f, 2) {
        Some(cu) => get_all_strings_of(&parse_fields(cu)?, 2),
        None => Vec::new(),
    };
    Ok(RendezvousInfo {
        addr: addr.to_string(),
        rtt_ms,
        observed_port,
        rendezvous_servers,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyCheck {
    Accepted,
    Rejected,
}

/// Tests a server key against hbbs. See the module docs for side effects.
pub fn check_key(host: &str, key: &str, timeout: Duration) -> Result<KeyCheck> {
    let addr = resolve(host, DEFAULT_RENDEZVOUS_PORT)?;
    let mut ph = Vec::new();
    put_len_field(&mut ph, 1, random_probe_id().as_bytes());
    put_len_field(&mut ph, 3, key.trim().as_bytes());
    let reply = roundtrip(addr, &rendezvous_message(RM_PUNCH_HOLE_REQUEST, &ph), timeout)?;
    let top = parse_fields(&reply)?;
    let body = get_bytes_of(&top, RM_PUNCH_HOLE_RESPONSE)
        .ok_or_else(|| Error::Protocol("no PunchHoleResponse".into()))?;
    let failure = get_varint_of(&parse_fields(body)?, 3);
    Ok(if failure == PUNCH_HOLE_FAILURE_LICENSE_MISMATCH {
        KeyCheck::Rejected
    } else {
        KeyCheck::Accepted
    })
}

/// True when hbbs refuses clients without a key.
pub fn requires_key(host: &str, timeout: Duration) -> Result<bool> {
    Ok(check_key(host, "", timeout)? == KeyCheck::Rejected)
}

fn random_probe_id() -> String {
    // Non-numeric so it can never collide with a real RustDesk ID.
    format!("rdcb-probe-{:016x}", rand::random::<u64>())
}

/// Plain TCP reachability (used for hbbr and the websocket ports).
pub fn tcp_open(host: &str, default_port: u16, timeout: Duration) -> bool {
    resolve(host, default_port)
        .and_then(|a| connect(a, timeout))
        .is_ok()
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiInfo {
    pub url: String,
    pub status: u16,
    /// Login options announced by the API (e.g. OIDC providers).
    pub login_options: Vec<String>,
}

/// Probes `<base>/api/login-options` over plain HTTP. HTTPS endpoints are
/// probed by the frontends (they have a TLS-capable HTTP client).
pub fn probe_api_http(base: &str, timeout: Duration) -> Result<ApiInfo> {
    let rest = base
        .strip_prefix("http://")
        .ok_or_else(|| Error::Protocol("only http:// is supported here".into()))?;
    let authority = rest.split('/').next().unwrap_or_default();
    let addr = resolve(authority, 80)?;
    let mut s = connect(addr, timeout)?;
    let req = format!(
        "GET /api/login-options HTTP/1.1\r\nHost: {authority}\r\nAccept: application/json\r\nConnection: close\r\nUser-Agent: rdcb\r\n\r\n"
    );
    std::io::Write::write_all(&mut s, req.as_bytes())?;
    let mut resp = Vec::new();
    s.take(256 * 1024).read_to_end(&mut resp)?;
    parse_api_response(base, &resp)
}

fn parse_api_response(base: &str, resp: &[u8]) -> Result<ApiInfo> {
    let split = resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| Error::Protocol("malformed HTTP response".into()))?;
    let head = String::from_utf8_lossy(&resp[..split]);
    let body = &resp[split + 4..];
    let status: u16 = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| Error::Protocol("malformed HTTP status".into()))?;
    let chunked = head.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("transfer-encoding:") && l.contains("chunked")
    });
    let body = if chunked { dechunk(body) } else { body.to_vec() };
    let text = String::from_utf8_lossy(&body);
    let login_options = serde_json::from_str::<Vec<String>>(text.trim()).unwrap_or_default();
    Ok(ApiInfo {
        url: base.trim_end_matches('/').to_owned(),
        status,
        login_options,
    })
}

/// Decodes a chunked HTTP body; chunk sizes count bytes, so this works on
/// bytes, not text.
fn dechunk(mut rest: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(eol) = rest.windows(2).position(|w| w == b"\r\n") {
        let size = String::from_utf8_lossy(&rest[..eol]);
        let Ok(n) = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16) else { break };
        let data = &rest[eol + 2..];
        if n == 0 || data.len() < n {
            break;
        }
        out.extend_from_slice(&data[..n]);
        rest = &data[n..];
        if rest.starts_with(b"\r\n") {
            rest = &rest[2..];
        }
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct ServerReport {
    pub host: String,
    pub rendezvous: Option<RendezvousInfo>,
    pub rendezvous_error: Option<String>,
    pub relay_open: bool,
    pub websocket_open: bool,
    pub api: Option<ApiInfo>,
    pub key_required: Option<bool>,
    pub key_check: Option<KeyCheck>,
}

/// What `full_report` checks beyond reachability. Key checks with a wrong
/// (or empty) key leave a warning in the hbbs log, so they are opt-in.
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyProbe<'a> {
    pub check_required: bool,
    pub key: Option<&'a str>,
}

/// Full check of one server.
pub fn full_report(host: &str, keys: KeyProbe<'_>, timeout: Duration) -> ServerReport {
    let (h, port) = split_host_port(host.trim());
    let rport = port.unwrap_or(DEFAULT_RENDEZVOUS_PORT);
    let (rendezvous, rendezvous_error) = match probe_rendezvous(host, timeout) {
        Ok(i) => (Some(i), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let fmt = |p: u16| {
        if h.contains(':') {
            format!("[{h}]:{p}")
        } else {
            format!("{h}:{p}")
        }
    };
    // Upstream derives the other ports from the rendezvous port:
    // API = port - 2, relay = port + 1, websocket = port + 2.
    let relay_open = tcp_open(&fmt(rport.saturating_add(1)), DEFAULT_RELAY_PORT, timeout);
    let websocket_open = tcp_open(&fmt(rport.saturating_add(2)), rport, timeout);
    let api = rport
        .checked_sub(2)
        .and_then(|p| probe_api_http(&format!("http://{}", fmt(p)), timeout).ok());
    let (key_required, key_check) = if rendezvous.is_some() {
        (
            keys.check_required
                .then(|| requires_key(host, timeout).ok())
                .flatten(),
            keys.key
                .filter(|k| !k.trim().is_empty())
                .and_then(|k| check_key(host, k, timeout).ok()),
        )
    } else {
        (None, None)
    };
    ServerReport {
        host: host.trim().to_owned(),
        rendezvous,
        rendezvous_error,
        relay_open,
        websocket_open,
        api,
        key_required,
        key_check,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    /// Minimal fake hbbs: answers TestNat and checks the key "good".
    fn fake_hbbs() -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let req = wire::read_frame(&mut s).unwrap();
                let top = parse_fields(&req).unwrap();
                let reply = if get_bytes_of(&top, RM_TEST_NAT_REQUEST).is_some() {
                    let mut cu = Vec::new();
                    put_varint_field(&mut cu, 1, 5);
                    put_len_field(&mut cu, 2, b"rd.example.org");
                    let mut r = Vec::new();
                    put_varint_field(&mut r, 1, 4242);
                    put_len_field(&mut r, 2, &cu);
                    rendezvous_message(RM_TEST_NAT_RESPONSE, &r)
                } else {
                    let ph = parse_fields(get_bytes_of(&top, RM_PUNCH_HOLE_REQUEST).unwrap()).unwrap();
                    let mut r = Vec::new();
                    if get_bytes_of(&ph, 3).unwrap_or_default() != b"good" {
                        put_varint_field(&mut r, 3, 3);
                    }
                    rendezvous_message(RM_PUNCH_HOLE_RESPONSE, &r)
                };
                wire::write_frame(&mut s, &reply).unwrap();
                s.flush().unwrap();
            }
        });
        addr
    }

    #[test]
    fn probe_and_key_check() {
        let addr = fake_hbbs().to_string();
        let t = Duration::from_secs(2);
        let info = probe_rendezvous(&addr, t).unwrap();
        assert_eq!(info.observed_port, 4242);
        assert_eq!(info.rendezvous_servers, vec!["rd.example.org".to_string()]);
        assert_eq!(check_key(&addr, "good", t).unwrap(), KeyCheck::Accepted);
        assert_eq!(check_key(&addr, "bad", t).unwrap(), KeyCheck::Rejected);
        assert!(requires_key(&addr, t).unwrap());
    }

    #[test]
    fn api_response_parsing() {
        let r = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nf\r\n[\"common-oidc/x\r\n2\r\n\"]\r\n0\r\n\r\n";
        let i = parse_api_response("http://h:21114", r).unwrap();
        assert_eq!(i.status, 200);
        assert_eq!(i.login_options, vec!["common-oidc/x".to_string()]);
        // Multi-byte text split across chunks must not panic.
        let r = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n[\"\xc3\r\n3\r\n\xa4\"]\r\n0\r\n\r\n";
        let i = parse_api_response("http://h", r).unwrap();
        assert_eq!(i.login_options, vec!["ä".to_string()]);
    }
}
