//! Dungeon Blitz gear tracker core: passive capture of the game's own traffic and decoding into
//! events. Nothing is ever sent to the game or the server, and the game process is never touched.

pub mod bits;
pub mod changes;
pub mod data;
pub mod net;
pub mod npcap;
pub mod odds;
pub mod pcapng;
pub mod protocol;
pub mod store;
pub mod tracker;
pub mod views;

use std::net::{Ipv4Addr, ToSocketAddrs, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;

use anyhow::{Context, Result};
use serde::Serialize;

pub use protocol::{Event, GearRef};

pub const SERVER_HOST: &str = "dungeonblitzr.theminesa.studio";
/// Used when the host name can't be resolved.
pub const FALLBACK_SERVER_IP: Ipv4Addr = Ipv4Addr::new(35, 241, 250, 170);

/// The game server's IPv4 addresses.
pub fn resolve_server() -> Vec<Ipv4Addr> {
    let mut ips = resolve(SERVER_HOST);
    if ips.is_empty() {
        ips.push(FALLBACK_SERVER_IP);
    }
    ips
}

/// A host name's IPv4 addresses (none if it can't be resolved).
pub fn resolve(host: &str) -> Vec<Ipv4Addr> {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return vec![ip];
    }
    (host, net::GAME_PORT)
        .to_socket_addrs()
        .map(|addrs| {
            addrs
                .filter_map(|a| match a.ip() {
                    std::net::IpAddr::V4(v4) => Some(v4),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// An event with the capture time of the packet that produced it (seconds since the epoch).
#[derive(Debug, Clone, Serialize)]
pub struct TimedEvent {
    pub ts: f64,
    #[serde(flatten)]
    pub event: Event,
}

/// Frames in, events out.
pub struct Decoder {
    reassembler: net::Reassembler,
    /// Live: look host names up to follow the game to servers it's sent to. Off for replays,
    /// which follow every host on the game port anyway.
    resolve: bool,
    /// host names the game was sent to
    hosts: Vec<String>,
    /// addresses on the game port already checked and found not to be the game's
    not_game: std::collections::HashSet<Ipv4Addr>,
    /// the capture filter needs widening (new server address or port)
    filter_changed: bool,
    /// the filter the capture has now: setting a filter makes Npcap drop what it had buffered,
    /// so it's only set again when it really changes
    last_filter: String,
}

impl Decoder {
    pub fn new(server_ips: Vec<Ipv4Addr>) -> Self {
        let resolve = !server_ips.is_empty();
        let reassembler = net::Reassembler::new(server_ips);
        let last_filter = filter_for(reassembler.server_ips(), reassembler.ports());
        Self { reassembler, resolve, hosts: vec![SERVER_HOST.to_string()], not_game: Default::default(), filter_changed: false, last_filter }
    }

    /// The capture filter for the servers and ports followed so far (see `filter_for`).
    pub fn filter(&self) -> String {
        filter_for(self.reassembler.server_ips(), self.reassembler.ports())
    }

    /// A new filter, when what's followed has grown since the last call and the filter text
    /// is different. A port inside `GAME_PORT_RANGE` (dungeons on 8102...) is already captured:
    /// setting the same filter again would only lose the packets of the map being loaded.
    pub fn take_filter_change(&mut self) -> Option<String> {
        if !std::mem::take(&mut self.filter_changed) {
            return None;
        }
        let f = self.filter();
        if f == self.last_filter {
            return None;
        }
        self.last_filter = f.clone();
        Some(f)
    }

    pub fn feed(&mut self, ts: f64, linktype: u16, frame: &[u8]) -> Vec<TimedEvent> {
        let Some(seg) = net::parse_tcp(linktype, frame) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        // The game opening a connection to an address we don't follow: the server may have
        // moved, or sent it to another machine. Check the game's host names again.
        if self.resolve && seg.syn && self.reassembler.is_game_port(seg.dst.port) && !self.reassembler.is_server(&seg.dst) && !self.not_game.contains(&seg.dst.ip) {
            match self.hosts.iter().find(|h| resolve(h).contains(&seg.dst.ip)) {
                Some(host) => {
                    self.filter_changed |= self.reassembler.add_server(seg.dst.ip);
                    out.push(TimedEvent { ts, event: Event::ServerFound { ip: seg.dst.ip.to_string(), host: host.clone() } });
                }
                None => {
                    self.not_game.insert(seg.dst.ip);
                }
            }
        }
        for event in self.reassembler.push(ts, &seg).iter().filter_map(protocol::decode) {
            // Sent to another host or port for the next map: follow it there before the game connects.
            if let Event::MapEntered { port, .. } = &event {
                if let Ok(port) = u16::try_from(*port) {
                    self.filter_changed |= self.reassembler.add_port(port);
                }
            }
            if let (true, Event::MapEntered { host, .. }) = (self.resolve, &event) {
                if !host.is_empty() && !self.hosts.contains(host) {
                    self.hosts.push(host.clone());
                }
                for ip in resolve(host) {
                    if self.reassembler.add_server(ip) {
                        self.filter_changed = true;
                        self.not_game.remove(&ip);
                        out.push(TimedEvent { ts, event: Event::ServerFound { ip: ip.to_string(), host: host.clone() } });
                    }
                }
            }
            out.push(TimedEvent { ts, event });
        }
        out
    }
}

/// The game's server ports: 8080, and the ports dungeon instances run on (8101-8103 seen).
pub const GAME_PORT_RANGE: (u16, u16) = (8000, 8999);

/// BPF filter for these servers and ports: every port in `GAME_PORT_RANGE` on any host (so a
/// moved server is noticed), the known ports on any host, and all TCP to the known servers.
///
/// Wide from the start on purpose: the game opens the connection to a new dungeon port within
/// a millisecond of being told about it, before a widened filter can reach the capture thread,
/// and a connection whose first packet (SYN) is missed is never followed. That lost whole runs
/// the first time each port came up (2026-12-19: three Dread runs, a Legendary drop among them).
/// The decoder picks out the game's connections, so the extra traffic costs next to nothing.
pub fn filter_for(ips: &[Ipv4Addr], ports: &[u16]) -> String {
    let (lo, hi) = GAME_PORT_RANGE;
    let mut any = vec![format!("portrange {lo}-{hi}")];
    any.extend(ports.iter().filter(|p| !(lo..=hi).contains(*p)).map(|p| format!("port {p}")));
    any.extend(ips.iter().map(|ip| format!("host {ip}")));
    format!("tcp and ({})", any.join(" or "))
}

/// Decodes a saved capture.
pub fn replay_file(path: &Path, server_ips: Vec<Ipv4Addr>) -> Result<Vec<TimedEvent>> {
    let mut decoder = Decoder::new(server_ips);
    let mut out = Vec::new();
    for f in pcapng::read_file(path)? {
        out.extend(decoder.feed(f.ts, f.linktype, &f.data));
    }
    Ok(out)
}

/// The adapter that carries traffic to the server: the one holding the local address the OS
/// picks for that route (no packet is sent to find it out).
pub fn pick_device(npcap: &npcap::Npcap, server: Ipv4Addr) -> Result<npcap::Device> {
    let devices = npcap.devices()?;
    let local = UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect((server, net::GAME_PORT))?;
            s.local_addr()
        })
        .ok()
        .and_then(|a| match a.ip() {
            std::net::IpAddr::V4(v4) => Some(v4),
            _ => None,
        });
    if let Some(ip) = local {
        if let Some(d) = devices.iter().find(|d| d.ipv4.contains(&ip)) {
            return Ok(d.clone());
        }
    }
    devices
        .into_iter()
        .find(|d| d.ipv4.iter().any(|ip| !ip.is_loopback()))
        .context("no network adapter with an IPv4 address")
}

pub struct RawFrame {
    pub ts: f64,
    pub linktype: u16,
    pub data: Vec<u8>,
}

/// A running live capture. Dropping it stops the capture thread.
pub struct LiveCapture {
    pub device: npcap::Device,
    pub frames: Receiver<Result<RawFrame, String>>,
    stop: Arc<AtomicBool>,
    new_filter: Arc<std::sync::Mutex<Option<String>>>,
}

impl LiveCapture {
    /// Captures this machine's traffic on the game port on `device` (or the adapter that reaches
    /// `server_ips[0]`).
    pub fn start(server_ips: &[Ipv4Addr], device: Option<&str>) -> Result<Self> {
        let npcap = npcap::Npcap::load()?;
        let device = match device {
            Some(name) => npcap
                .devices()?
                .into_iter()
                .find(|d| d.name == name || d.description == name)
                .with_context(|| format!("no adapter named {name}"))?,
            None => pick_device(&npcap, server_ips[0])?,
        };
        // The game's port range on any host, and everything to the known servers: the decoder
        // picks out the game's connections and widens this as the game is sent elsewhere.
        let filter = filter_for(server_ips, &[net::GAME_PORT]);
        let mut cap = npcap.open(&device.name, &filter, 200)?;
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let new_filter: Arc<std::sync::Mutex<Option<String>>> = Default::default();
        let pending = Arc::clone(&new_filter);
        thread::Builder::new().name("capture".into()).spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                if let Some(f) = pending.lock().unwrap().take() {
                    if let Err(e) = cap.set_filter(&f) {
                        let _ = tx.send(Err(format!("{e:#}")));
                        break;
                    }
                }
                match cap.next() {
                    Ok(npcap::Next::Frame { ts, data }) => {
                        if tx.send(Ok(RawFrame { ts, linktype: cap.linktype, data })).is_err() {
                            break;
                        }
                    }
                    Ok(npcap::Next::Timeout) => {}
                    Err(e) => {
                        let _ = tx.send(Err(e.to_string()));
                        break;
                    }
                }
            }
        })?;
        Ok(Self { device, frames: rx, stop, new_filter })
    }

    /// Changes what's captured, from the next frame on.
    pub fn set_filter(&self, filter: String) {
        *self.new_filter.lock().unwrap() = Some(filter);
    }
}

impl Drop for LiveCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
