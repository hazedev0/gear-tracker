//! Frames → TCP segments → ordered byte streams → game packets.
//!
//! Game socket framing: big-endian u16 packet id, big-endian u16 payload length, then the payload.
//! A connection is only followed from its SYN, because a stream joined halfway can't be split
//! into packets reliably. The game opens a new world connection on every map change, so a
//! tracker started mid-session picks up at the next map load.

use std::collections::{BTreeMap, HashMap};
use std::net::Ipv4Addr;

/// The server-side port of the game socket.
pub const GAME_PORT: u16 = 8080;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Endpoint {
    pub ip: Ipv4Addr,
    pub port: u16,
}

pub struct TcpSegment<'a> {
    pub src: Endpoint,
    pub dst: Endpoint,
    pub seq: u32,
    pub syn: bool,
    pub fin_or_rst: bool,
    pub payload: &'a [u8],
}

/// Parses an Ethernet (linktype 1) or raw IPv4 (101/228) frame holding TCP.
pub fn parse_tcp(linktype: u16, frame: &[u8]) -> Option<TcpSegment<'_>> {
    let mut off = match linktype {
        1 => {
            if frame.len() < 14 {
                return None;
            }
            let mut off = 14;
            let mut ethertype = u16::from_be_bytes([frame[12], frame[13]]);
            while ethertype == 0x8100 || ethertype == 0x88A8 {
                if frame.len() < off + 4 {
                    return None;
                }
                ethertype = u16::from_be_bytes([frame[off + 2], frame[off + 3]]);
                off += 4;
            }
            if ethertype != 0x0800 {
                return None;
            }
            off
        }
        101 | 228 => 0,
        _ => return None,
    };
    let ip = frame.get(off..)?;
    if ip.len() < 20 || ip[0] >> 4 != 4 || ip[9] != 6 {
        return None;
    }
    // Fragments (other than the first, unfragmented case) are not reassembled.
    let frag = u16::from_be_bytes([ip[6], ip[7]]);
    if frag & 0x3FFF != 0 {
        return None;
    }
    let ihl = ((ip[0] & 0x0F) as usize) * 4;
    // Outgoing segments that the network card splits itself (TCP segmentation offload) are
    // captured before the split, with a total length of 0: use what was captured.
    let declared = u16::from_be_bytes([ip[2], ip[3]]) as usize;
    let total = if declared < ihl + 20 { ip.len() } else { declared.min(ip.len()) };
    let src_ip = Ipv4Addr::new(ip[12], ip[13], ip[14], ip[15]);
    let dst_ip = Ipv4Addr::new(ip[16], ip[17], ip[18], ip[19]);
    off = ihl;
    let tcp = ip.get(off..total)?;
    if tcp.len() < 20 {
        return None;
    }
    let sport = u16::from_be_bytes([tcp[0], tcp[1]]);
    let dport = u16::from_be_bytes([tcp[2], tcp[3]]);
    let seq = u32::from_be_bytes([tcp[4], tcp[5], tcp[6], tcp[7]]);
    let doff = ((tcp[12] >> 4) as usize) * 4;
    let flags = tcp[13];
    Some(TcpSegment {
        src: Endpoint { ip: src_ip, port: sport },
        dst: Endpoint { ip: dst_ip, port: dport },
        seq,
        syn: flags & 0x02 != 0,
        fin_or_rst: flags & 0x05 != 0,
        payload: tcp.get(doff..).unwrap_or(&[]),
    })
}

/// One direction of one TCP connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FlowKey {
    pub src: Endpoint,
    pub dst: Endpoint,
}

/// A connection to the game server, identified by the client's local port.
pub type ConnId = u16;

#[derive(Debug, Clone)]
pub enum StreamEvent {
    /// The client opened a new connection to the game port.
    Opened { conn: ConnId },
    /// A game packet arrived in full.
    Packet { conn: ConnId, from_server: bool, ts: f64, id: u16, payload: Vec<u8> },
    /// Bytes went missing (capture drop); the stream skipped ahead to the next data it has.
    Lost { conn: ConnId },
    Closed { conn: ConnId },
}

/// Segments waiting behind a hole before the hole counts as lost (the capture missed it):
/// out-of-order arrivals fill in long before this.
const MAX_PENDING_SEGMENTS: usize = 64;

struct Flow {
    next_seq: u32,
    /// Out-of-order segments by sequence number.
    pending: BTreeMap<u32, Vec<u8>>,
    buf: Vec<u8>,
    /// After a skip the buffer may start inside a packet: find the next packet start before
    /// reading packets again, or every length read after it is wrong.
    resync: bool,
}

/// Game packet ids are small (the largest known is 0x1C0); anything else is not a header.
const MAX_PACKET_ID: u16 = 0x3FF;
/// Bytes kept waiting for a packet start after a skip before giving up on them.
const MAX_RESYNC_BUFFER: usize = 1 << 18;

impl Flow {
    fn new(isn: u32) -> Self {
        Self { next_seq: isn.wrapping_add(1), pending: BTreeMap::new(), buf: Vec::new(), resync: false }
    }

    /// Adds a segment. Returns true if bytes were lost and the stream had to skip ahead.
    fn add(&mut self, seq: u32, payload: &[u8]) -> bool {
        let delta = seq.wrapping_sub(self.next_seq) as i32;
        if delta > 0 {
            self.pending.insert(seq, payload.to_vec());
            if self.pending.len() <= MAX_PENDING_SEGMENTS {
                return false;
            }
            // Give up on the hole: continue from the earliest waiting segment. The client and
            // server write whole packets, so a segment start is usually a packet start again.
            let earliest = *self.pending.keys().min_by_key(|&&s| s.wrapping_sub(self.next_seq)).unwrap();
            self.next_seq = earliest;
            self.buf.clear();
            self.resync = true;
            self.drain();
            return true;
        }
        let skip = (-delta) as usize;
        if skip < payload.len() {
            self.buf.extend_from_slice(&payload[skip..]);
            self.next_seq = self.next_seq.wrapping_add((payload.len() - skip) as u32);
        }
        self.drain();
        false
    }

    /// Moves segments that are now in order into the buffer.
    fn drain(&mut self) {
        loop {
            let Some((&s, _)) = self.pending.iter().find(|(&s, _)| (s.wrapping_sub(self.next_seq) as i32) <= 0) else {
                break;
            };
            let data = self.pending.remove(&s).unwrap();
            let skip = self.next_seq.wrapping_sub(s) as usize;
            if skip < data.len() {
                self.buf.extend_from_slice(&data[skip..]);
                self.next_seq = self.next_seq.wrapping_add((data.len() - skip) as u32);
            }
        }
    }

    /// How many whole, plausible packets follow one another from `at`, and whether they end
    /// exactly at the end of the buffer.
    fn chain(&self, mut at: usize) -> (usize, bool) {
        let mut n = 0;
        loop {
            let b = &self.buf[at..];
            if b.is_empty() {
                return (n, true);
            }
            if b.len() < 4 {
                return (n, false);
            }
            let id = u16::from_be_bytes([b[0], b[1]]);
            let len = u16::from_be_bytes([b[2], b[3]]) as usize;
            if id == 0 || id > MAX_PACKET_ID || b.len() < 4 + len {
                return (n, false);
            }
            n += 1;
            at += 4 + len;
        }
    }

    /// After a skip: drops the bytes before the first offset where at least two plausible
    /// packets follow one another (or one that ends the buffer). False while there isn't
    /// enough data to tell yet.
    fn find_packet_start(&mut self) -> bool {
        for at in 0..self.buf.len() {
            let (n, to_end) = self.chain(at);
            if n >= 2 || (n == 1 && to_end) {
                self.buf.drain(..at);
                self.resync = false;
                return true;
            }
        }
        if self.buf.len() > MAX_RESYNC_BUFFER {
            self.buf.clear();
        }
        false
    }

    /// Splits complete game packets off the front of the buffer.
    fn take_packets(&mut self) -> Vec<(u16, Vec<u8>)> {
        if self.resync && !self.find_packet_start() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut start = 0;
        loop {
            let b = &self.buf[start..];
            if b.first() == Some(&b'<') {
                // Flash socket policy request/answer, NUL terminated.
                match b.iter().position(|&c| c == 0) {
                    Some(end) => {
                        start += end + 1;
                        continue;
                    }
                    None => break,
                }
            }
            if b.len() < 4 {
                break;
            }
            let id = u16::from_be_bytes([b[0], b[1]]);
            let len = u16::from_be_bytes([b[2], b[3]]) as usize;
            if b.len() < 4 + len {
                break;
            }
            out.push((id, b[4..4 + len].to_vec()));
            start += 4 + len;
        }
        self.buf.drain(..start);
        out
    }
}

/// Follows every connection between the client and the game server.
pub struct Reassembler {
    server_ips: Vec<Ipv4Addr>,
    /// the game port, and the ports the server sent the game to (dungeon instances can run on
    /// others, e.g. 8102)
    ports: Vec<u16>,
    flows: HashMap<FlowKey, Flow>,
}

impl Reassembler {
    pub fn new(server_ips: Vec<Ipv4Addr>) -> Self {
        Self { server_ips, ports: vec![GAME_PORT], flows: HashMap::new() }
    }

    /// With no server IPs given, any host on a game port counts (for replaying old captures:
    /// the server's address changes over time).
    pub fn is_server(&self, e: &Endpoint) -> bool {
        self.ports.contains(&e.port) && (self.server_ips.is_empty() || self.server_ips.contains(&e.ip))
    }

    pub fn is_game_port(&self, port: u16) -> bool {
        self.ports.contains(&port)
    }

    pub fn server_ips(&self) -> &[Ipv4Addr] {
        &self.server_ips
    }

    pub fn ports(&self) -> &[u16] {
        &self.ports
    }

    /// Follows connections on this port from now on.
    pub fn add_port(&mut self, port: u16) -> bool {
        if port == 0 || self.ports.contains(&port) {
            return false;
        }
        self.ports.push(port);
        true
    }

    /// Follows connections with this address from now on.
    pub fn add_server(&mut self, ip: Ipv4Addr) -> bool {
        if self.server_ips.is_empty() || self.server_ips.contains(&ip) {
            return false;
        }
        self.server_ips.push(ip);
        true
    }

    pub fn push(&mut self, ts: f64, seg: &TcpSegment<'_>) -> Vec<StreamEvent> {
        let from_server = self.is_server(&seg.src);
        if !from_server && !self.is_server(&seg.dst) {
            return Vec::new();
        }
        let conn: ConnId = if from_server { seg.dst.port } else { seg.src.port };
        let key = FlowKey { src: seg.src, dst: seg.dst };
        let mut events = Vec::new();

        if seg.syn {
            if !from_server {
                // A reused port means the old connection is gone.
                let reverse = FlowKey { src: seg.dst, dst: seg.src };
                self.flows.remove(&reverse);
                events.push(StreamEvent::Opened { conn });
            }
            self.flows.insert(key, Flow::new(seg.seq));
        }

        let Some(flow) = self.flows.get_mut(&key) else {
            return events; // joined mid-connection: wait for the next one
        };
        if !seg.payload.is_empty() {
            if flow.add(seg.seq, seg.payload) {
                events.push(StreamEvent::Lost { conn });
            }
            for (id, payload) in flow.take_packets() {
                events.push(StreamEvent::Packet { conn, from_server, ts, id, payload });
            }
        }
        if seg.fin_or_rst {
            self.flows.remove(&key);
            if from_server || seg.payload.is_empty() {
                events.push(StreamEvent::Closed { conn });
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(src_port: u16, dst_port: u16, seq: u32, syn: bool, payload: &[u8]) -> (Endpoint, Endpoint, u32, bool, Vec<u8>) {
        let server = Ipv4Addr::new(1, 2, 3, 4);
        let me = Ipv4Addr::new(10, 0, 0, 2);
        let (s, d) = if src_port == GAME_PORT {
            (Endpoint { ip: server, port: src_port }, Endpoint { ip: me, port: dst_port })
        } else {
            (Endpoint { ip: me, port: src_port }, Endpoint { ip: server, port: dst_port })
        };
        (s, d, seq, syn, payload.to_vec())
    }

    fn push(r: &mut Reassembler, s: (Endpoint, Endpoint, u32, bool, Vec<u8>)) -> Vec<StreamEvent> {
        let t = TcpSegment { src: s.0, dst: s.1, seq: s.2, syn: s.3, fin_or_rst: false, payload: &s.4 };
        r.push(0.0, &t)
    }

    #[test]
    fn splits_packets_across_and_out_of_order() {
        let mut r = Reassembler::new(vec![Ipv4Addr::new(1, 2, 3, 4)]);
        push(&mut r, seg(5000, GAME_PORT, 99, true, &[]));
        push(&mut r, seg(GAME_PORT, 5000, 499, true, &[]));
        // stream 00 10 00 03 01 02 03 | 00 33 00 01 09: packet 0x10 [1,2,3] then 0x33 [9],
        // sent as two overlapping segments that arrive out of order
        let ev = push(&mut r, seg(GAME_PORT, 5000, 503, false, &[3, 1, 2, 3, 0, 0x33, 0, 1, 9]));
        assert!(ev.is_empty());
        let ev = push(&mut r, seg(GAME_PORT, 5000, 500, false, &[0, 0x10, 0, 3, 1]));
        let ids: Vec<u16> = ev
            .iter()
            .filter_map(|e| if let StreamEvent::Packet { id, .. } = e { Some(*id) } else { None })
            .collect();
        assert_eq!(ids, vec![0x10, 0x33]);
        // retransmission produces nothing new
        assert!(push(&mut r, seg(GAME_PORT, 5000, 500, false, &[0, 0x10, 0, 3, 1])).is_empty());
    }

    #[test]
    fn skips_a_hole_that_never_fills() {
        let mut r = Reassembler::new(vec![Ipv4Addr::new(1, 2, 3, 4)]);
        push(&mut r, seg(5000, GAME_PORT, 99, true, &[]));
        // bytes 100..104 never arrive; whole packets keep coming after them
        let mut seq = 104;
        let mut got = Vec::new();
        for _ in 0..=MAX_PENDING_SEGMENTS {
            got.extend(push(&mut r, seg(5000, GAME_PORT, seq, false, &[0, 0x2A, 0, 1, 7])));
            seq += 5;
        }
        assert!(got.iter().any(|e| matches!(e, StreamEvent::Lost { .. })));
        let packets = got.iter().filter(|e| matches!(e, StreamEvent::Packet { id: 0x2A, .. })).count();
        assert_eq!(packets, MAX_PENDING_SEGMENTS + 1, "everything after the hole is recovered");
    }

    #[test]
    fn finds_the_next_packet_after_a_hole_inside_a_packet() {
        let mut r = Reassembler::new(vec![Ipv4Addr::new(1, 2, 3, 4)]);
        push(&mut r, seg(GAME_PORT, 5000, 99, true, &[]));
        // The start of a long packet never arrives: the first segment after the hole is the
        // end of it (bytes that look nothing like a header), then whole packets follow.
        let mut seq = 300;
        let mut got = push(&mut r, seg(GAME_PORT, 5000, seq, false, &[0xAB, 0xCD, 0xEF, 0x99, 0x42, 0x17]));
        seq += 6;
        for _ in 0..MAX_PENDING_SEGMENTS {
            got.extend(push(&mut r, seg(GAME_PORT, 5000, seq, false, &[0, 0x33, 0, 2, 7, 8])));
            seq += 6;
        }
        assert!(got.iter().any(|e| matches!(e, StreamEvent::Lost { .. })));
        let packets = got.iter().filter(|e| matches!(e, StreamEvent::Packet { id: 0x33, .. })).count();
        assert_eq!(packets, MAX_PENDING_SEGMENTS, "every whole packet after the hole is read");
        assert!(got.iter().all(|e| !matches!(e, StreamEvent::Packet { id, .. } if *id != 0x33)), "nothing made up from the cut packet");
    }

    #[test]
    fn reads_offloaded_segments_with_zero_ip_length() {
        // Ethernet + IPv4 (total length 0) + TCP header + 4 payload bytes
        let mut f = vec![0u8; 14];
        f[12] = 0x08;
        let mut ip = vec![0x45, 0, 0, 0, 0, 0, 0x40, 0, 64, 6, 0, 0, 10, 0, 0, 2, 1, 2, 3, 4];
        let mut tcp = vec![0u8; 20];
        tcp[0..2].copy_from_slice(&5000u16.to_be_bytes());
        tcp[2..4].copy_from_slice(&GAME_PORT.to_be_bytes());
        tcp[12] = 5 << 4;
        ip.extend(tcp);
        ip.extend([0, 0x2A, 0, 0]);
        f.extend(ip);
        let s = parse_tcp(1, &f).expect("parsed");
        assert_eq!(s.payload, &[0, 0x2A, 0, 0]);
    }

    #[test]
    fn ignores_connections_joined_midway() {
        let mut r = Reassembler::new(vec![Ipv4Addr::new(1, 2, 3, 4)]);
        assert!(push(&mut r, seg(GAME_PORT, 5000, 500, false, &[0, 0x10, 0, 0])).is_empty());
    }
}
