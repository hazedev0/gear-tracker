//! The live decoder follows the game to whatever server it's sent to, not just the address the
//! server's name had when the tracker started.

use std::net::Ipv4Addr;

use dbt_core::{Decoder, Event};

/// MSB-first bit writer, the game's packet format.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    n: usize,
}

impl Bits {
    fn bits(&mut self, v: u32, n: u32) -> &mut Self {
        for i in (0..n).rev() {
            if self.n % 8 == 0 {
                self.out.push(0);
            }
            if (v >> i) & 1 == 1 {
                *self.out.last_mut().unwrap() |= 0x80 >> (self.n % 8);
            }
            self.n += 1;
        }
        self
    }
    fn uint(&mut self, v: u32) -> &mut Self {
        let p = (0..16).find(|p| (p + 1) * 2 >= 32 || v < 1 << ((p + 1) * 2)).unwrap();
        self.bits(p, 4).bits(v, (p + 1) * 2)
    }
    fn string(&mut self, s: &str) -> &mut Self {
        self.bits(s.len() as u32, 16);
        for b in s.bytes() {
            self.bits(b as u32, 8);
        }
        self
    }
}

/// ENTER_WORLD (0x21) moving the player to `map` on `host`.
fn enter_world(map: &str, host: &str) -> Vec<u8> {
    enter_world_port(map, host, 8080)
}

fn enter_world_port(map: &str, host: &str, port: u32) -> Vec<u8> {
    let mut b = Bits::default();
    b.uint(7).uint(0).string("door").bits(0, 1).string(host).uint(port).string("Levels.swf").bits(30, 6).bits(30, 6).string(map);
    let mut p = vec![0x00, 0x21];
    p.extend((b.out.len() as u16).to_be_bytes());
    p.extend(b.out);
    p
}

/// A raw IPv4 frame (link type 101) carrying one TCP segment.
fn frame(src: (Ipv4Addr, u16), dst: (Ipv4Addr, u16), seq: u32, syn: bool, payload: &[u8]) -> Vec<u8> {
    let mut ip = vec![0x45, 0, 0, 0, 0, 0, 0, 0, 64, 6, 0, 0];
    ip.extend(src.0.octets());
    ip.extend(dst.0.octets());
    let mut tcp = Vec::new();
    tcp.extend(src.1.to_be_bytes());
    tcp.extend(dst.1.to_be_bytes());
    tcp.extend(seq.to_be_bytes());
    tcp.extend([0, 0, 0, 0, 0x50, if syn { 0x02 } else { 0x18 }, 0xff, 0xff, 0, 0, 0, 0]);
    tcp.extend(payload);
    let total = (ip.len() + tcp.len()) as u16;
    ip[2..4].copy_from_slice(&total.to_be_bytes());
    ip.extend(tcp);
    ip
}

#[test]
fn follows_the_game_to_another_server() {
    let me = Ipv4Addr::new(192, 168, 1, 10);
    let (old, new) = (Ipv4Addr::new(10, 1, 1, 1), Ipv4Addr::new(10, 2, 2, 2));
    let mut d = Decoder::new(vec![old]);
    let mut events = Vec::new();
    let mut feed = |f: Vec<u8>| events.extend(d.feed(0.0, 101, &f).into_iter().map(|e| e.event));

    // town, on the server we know about
    feed(frame((me, 50000), (old, 8080), 100, true, &[]));
    feed(frame((old, 8080), (me, 50000), 500, true, &[]));
    feed(frame((old, 8080), (me, 50000), 501, false, &enter_world("SRN_Mission3Hard", &new.to_string())));
    // the dungeon, on another machine
    feed(frame((me, 50001), (new, 8080), 900, true, &[]));
    feed(frame((new, 8080), (me, 50001), 700, true, &[]));
    feed(frame((new, 8080), (me, 50001), 701, false, &enter_world("SwampRoadNorthHard", &new.to_string())));

    let maps: Vec<&str> = events.iter().filter_map(|e| if let Event::MapEntered { map, .. } = e { Some(map.as_str()) } else { None }).collect();
    assert_eq!(maps, ["SRN_Mission3Hard", "SwampRoadNorthHard"], "{events:?}");
    assert!(events.iter().any(|e| matches!(e, Event::ServerFound { ip, .. } if *ip == new.to_string())));
}

#[test]
fn ignores_other_programs_on_the_port() {
    let me = Ipv4Addr::new(192, 168, 1, 10);
    let (game, other) = (Ipv4Addr::new(10, 1, 1, 1), Ipv4Addr::new(10, 9, 9, 9));
    let mut d = Decoder::new(vec![game]);
    let mut events = Vec::new();
    // an address none of the game's host names has (the name lookup can't produce a 10.9.9.9 here)
    events.extend(d.feed(0.0, 101, &frame((me, 50002), (other, 8080), 1, true, &[])));
    events.extend(d.feed(0.0, 101, &frame((other, 8080), (me, 50002), 1, true, &[])));
    events.extend(d.feed(0.0, 101, &frame((other, 8080), (me, 50002), 2, false, &enter_world("CraftTown", "x"))));
    assert!(events.is_empty(), "{events:?}");
}

/// 2026-11-06: Svar's Spite (Dread) ran on port 8102 of the same server, and went uncounted.
#[test]
fn follows_the_game_to_another_port() {
    let me = Ipv4Addr::new(192, 168, 1, 10);
    let server = Ipv4Addr::new(10, 1, 1, 1);
    let mut d = Decoder::new(vec![server]);
    let mut events = Vec::new();
    d.feed(0.0, 101, &frame((me, 50000), (server, 8080), 100, true, &[]));
    d.feed(0.0, 101, &frame((server, 8080), (me, 50000), 500, true, &[]));
    events.extend(d.feed(0.0, 101, &frame((server, 8080), (me, 50000), 501, false, &enter_world_port("SRN_Mission3Hard", &server.to_string(), 8102))));
    // the capture filter has let port 8102 through from the start: there's no time to widen it
    // between ENTER_WORLD and the game's SYN (2026-12-19: whole runs lost to that race)
    let filter = d.filter();
    assert!(filter.contains("host 10.1.1.1") && filter.contains("portrange 8000-8999"), "{filter}");
    // ...and isn't set again: setting it makes Npcap drop what it had buffered, which lost the
    // start of a dungeon's connection (2026-12-21: a run with no drops or server packets read)
    assert_eq!(d.take_filter_change(), None);
    d.feed(0.0, 101, &frame((me, 50001), (server, 8102), 900, true, &[]));
    d.feed(0.0, 101, &frame((server, 8102), (me, 50001), 700, true, &[]));
    events.extend(d.feed(0.0, 101, &frame((server, 8102), (me, 50001), 701, false, &enter_world("SwampRoadNorthHard", &server.to_string()))));
    let maps: Vec<String> = events.iter().filter_map(|e| if let Event::MapEntered { map, .. } = &e.event { Some(map.clone()) } else { None }).collect();
    assert_eq!(maps, ["SRN_Mission3Hard", "SwampRoadNorthHard"], "the packets from port 8102 are read");
}

/// The very first filter already lets through any port a dungeon instance might be on, on any
/// host, so the game's first packet to a port it was just sent to is never filtered out.
#[test]
fn first_filter_covers_dungeon_ports() {
    let filter = dbt_core::filter_for(&[Ipv4Addr::new(10, 1, 1, 1)], &[8080]);
    assert_eq!(filter, "tcp and (portrange 8000-8999 or host 10.1.1.1)");
    let far = dbt_core::filter_for(&[], &[9500]);
    assert_eq!(far, "tcp and (portrange 8000-8999 or port 9500)", "ports outside the range stay listed");
}
