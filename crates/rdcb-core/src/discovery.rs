// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! LAN discovery of RustDesk servers.
//!
//! RustDesk servers do not announce themselves, so discovery scans the local
//! IPv4 networks for an open rendezvous port and then confirms each hit with
//! a protocol probe (`probe::full_report`).

use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use serde::Serialize;

use crate::probe::{self, ServerReport};
use crate::profile::DEFAULT_RENDEZVOUS_PORT;
use crate::{Error, Result};

/// Largest network we scan without an explicit request (a /22).
const MAX_AUTO_HOSTS: u32 = 1024;
/// Largest network we scan at all (a /16).
const MAX_HOSTS: u32 = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Ipv4Net {
    pub addr: Ipv4Addr,
    pub prefix: u8,
}

impl Ipv4Net {
    pub fn parse(s: &str) -> Result<Self> {
        let (a, p) = s
            .trim()
            .split_once('/')
            .ok_or_else(|| Error::InvalidProfile(format!("not a CIDR: {s}")))?;
        let addr: Ipv4Addr = a
            .parse()
            .map_err(|_| Error::InvalidProfile(format!("bad address: {a}")))?;
        let prefix: u8 = p
            .parse()
            .ok()
            .filter(|p| *p <= 32)
            .ok_or_else(|| Error::InvalidProfile(format!("bad prefix: {p}")))?;
        Ok(Ipv4Net { addr, prefix })
    }

    fn mask(&self) -> u32 {
        u32::MAX.checked_shl(32 - u32::from(self.prefix)).unwrap_or(0)
    }

    pub fn host_count(&self) -> u32 {
        match self.prefix {
            32 => 1,
            31 => 2,
            p => (1u64 << (32 - p)).saturating_sub(2).min(u64::from(u32::MAX)) as u32,
        }
    }

    /// Usable host addresses (without network and broadcast address).
    pub fn hosts(&self) -> Vec<Ipv4Addr> {
        let net = u32::from(self.addr) & self.mask();
        match self.prefix {
            32 => vec![self.addr],
            31 => vec![Ipv4Addr::from(net), Ipv4Addr::from(net + 1)],
            p => {
                let size = 1u64 << (32 - p);
                (1..size - 1).map(|i| Ipv4Addr::from(net.wrapping_add(i as u32))).collect()
            }
        }
    }

    /// Narrows a large interface network to the /22 around the own address.
    fn clamp_for_auto_scan(self) -> Self {
        if self.host_count() > MAX_AUTO_HOSTS {
            Ipv4Net { addr: self.addr, prefix: 22 }
        } else {
            self
        }
    }
}

impl std::fmt::Display for Ipv4Net {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", Ipv4Addr::from(u32::from(self.addr) & self.mask()), self.prefix)
    }
}

/// Private IPv4 networks of the local interfaces.
pub fn local_networks() -> Result<Vec<Ipv4Net>> {
    let mut nets = Vec::new();
    for iface in if_addrs::get_if_addrs()? {
        if iface.is_loopback() {
            continue;
        }
        if let if_addrs::IfAddr::V4(v4) = iface.addr {
            if !(v4.ip.is_private() || v4.ip.is_link_local()) {
                continue;
            }
            let prefix = u32::from(v4.netmask).leading_ones() as u8;
            let net = Ipv4Net { addr: v4.ip, prefix }.clamp_for_auto_scan();
            if !nets.iter().any(|n: &Ipv4Net| n.to_string() == net.to_string()) {
                nets.push(net);
            }
        }
    }
    Ok(nets)
}

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub networks: Vec<Ipv4Net>,
    pub port: u16,
    pub connect_timeout: Duration,
    pub probe_timeout: Duration,
    pub workers: usize,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            networks: Vec::new(),
            port: DEFAULT_RENDEZVOUS_PORT,
            connect_timeout: Duration::from_millis(400),
            probe_timeout: Duration::from_secs(2),
            workers: 128,
        }
    }
}

/// Progress events, e.g. for a progress bar in the UI.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ScanEvent {
    Started { total: usize },
    Progress { done: usize, total: usize },
    Found { report: ServerReport },
}

/// Scans the networks and returns a report for every confirmed hbbs.
/// `on_event` is called from worker threads.
pub fn scan(
    opts: &ScanOptions,
    on_event: impl Fn(ScanEvent) + Send + Sync + 'static,
) -> Result<Vec<ServerReport>> {
    let networks = if opts.networks.is_empty() {
        local_networks()?
    } else {
        opts.networks.clone()
    };
    let mut targets: Vec<Ipv4Addr> = Vec::new();
    for n in &networks {
        if targets.len() as u32 + n.host_count() > MAX_HOSTS {
            return Err(Error::InvalidProfile(format!("network {n} is too large to scan")));
        }
        for h in n.hosts() {
            if !targets.contains(&h) {
                targets.push(h);
            }
        }
    }
    let total = targets.len();
    let on_event = Arc::new(on_event);
    on_event(ScanEvent::Started { total });

    let queue = Arc::new(Mutex::new(targets.into_iter()));
    let done = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = mpsc::channel::<ServerReport>();
    let mut handles = Vec::new();
    for _ in 0..opts.workers.clamp(1, 512) {
        let queue = queue.clone();
        let done = done.clone();
        let tx = tx.clone();
        let on_event = on_event.clone();
        let opts = opts.clone();
        handles.push(std::thread::spawn(move || loop {
            let next = queue.lock().expect("queue poisoned").next();
            let Some(ip) = next else { break };
            let sa = SocketAddr::new(IpAddr::V4(ip), opts.port);
            if TcpStream::connect_timeout(&sa, opts.connect_timeout).is_ok() {
                let report = probe::full_report(
                    &sa.to_string(),
                    probe::KeyProbe::default(),
                    opts.probe_timeout,
                );
                if report.rendezvous.is_some() {
                    on_event(ScanEvent::Found { report: report.clone() });
                    tx.send(report).ok();
                }
            }
            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
            if d.is_multiple_of(16) || d == total {
                on_event(ScanEvent::Progress { done: d, total });
            }
        }));
    }
    drop(tx);
    for h in handles {
        h.join().ok();
    }
    let mut found: Vec<ServerReport> = rx.into_iter().collect();
    found.sort_by(|a, b| a.host.cmp(&b.host));
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cidr() {
        let n = Ipv4Net::parse("192.0.2.44/24").unwrap();
        assert_eq!(n.to_string(), "192.0.2.0/24");
        assert_eq!(n.host_count(), 254);
        let h = n.hosts();
        assert_eq!(h.first().unwrap().to_string(), "192.0.2.1");
        assert_eq!(h.last().unwrap().to_string(), "192.0.2.254");
        assert!(Ipv4Net::parse("10.0.0.0/33").is_err());
        // /0 must not overflow (scanning it is refused elsewhere).
        assert_eq!(Ipv4Net::parse("0.0.0.0/0").unwrap().host_count(), u32::MAX - 1);
        let big = Ipv4Net::parse("10.1.2.3/8").unwrap().clamp_for_auto_scan();
        assert_eq!(big.to_string(), "10.1.0.0/22");
    }
}
