//! dbcap: watch, record and replay the Dungeon Blitz events the gear tracker sees.
//!
//!   dbcap devices                      list network adapters
//!   dbcap live [--device NAME]         print events while you play
//!   dbcap record OUT.pcapng [--device NAME]
//!                                      same, and save the game traffic to a capture file
//!   dbcap replay FILE.pcapng           print the events in a saved capture
//!
//! Events are printed one JSON object per line. Capture files hold the login packet (account
//! email + token), so don't share them.

use std::path::PathBuf;

use anyhow::{bail, Result};
use dbt_core::{pcapng, resolve_server, Decoder, LiveCapture, TimedEvent};

fn print(e: &TimedEvent) {
    println!("{}", serde_json::to_string(e).unwrap());
}

fn usage() -> ! {
    eprintln!("usage: dbcap devices | live [--device NAME] | record OUT.pcapng [--device NAME] | replay FILE.pcapng");
    std::process::exit(2);
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let device = args.iter().position(|a| a == "--device").and_then(|i| args.get(i + 1)).cloned();
    match args.first().map(String::as_str) {
        Some("devices") => {
            let npcap = dbt_core::npcap::Npcap::load()?;
            let server = resolve_server();
            let best = dbt_core::pick_device(&npcap, server[0]).ok().map(|d| d.name);
            for d in npcap.devices()? {
                let mark = if Some(&d.name) == best.as_ref() { "*" } else { " " };
                println!("{mark} {}  {}  {:?}", d.name, d.description, d.ipv4);
            }
            println!("(* = the adapter used to reach {})", server[0]);
        }
        Some("replay") => {
            let Some(path) = args.get(1) else { usage() };
            for e in dbt_core::replay_file(&PathBuf::from(path), Vec::new())? {
                print(&e);
            }
        }
        Some(cmd @ ("live" | "record")) => {
            let out = if cmd == "record" {
                match args.get(1) {
                    Some(p) if !p.starts_with("--") => Some(PathBuf::from(p)),
                    _ => usage(),
                }
            } else {
                None
            };
            let server = resolve_server();
            let cap = LiveCapture::start(&server, device.as_deref())?;
            eprintln!("capturing on {} ({}) for {:?}; Ctrl+C to stop", cap.device.description, cap.device.name, server);
            let mut writer: Option<pcapng::Writer> = None;
            let mut decoder = Decoder::new(server);
            for frame in cap.frames.iter() {
                let frame = match frame {
                    Ok(f) => f,
                    Err(e) => bail!(e),
                };
                if let Some(path) = &out {
                    if writer.is_none() {
                        writer = Some(pcapng::Writer::create(path, frame.linktype)?);
                        eprintln!("recording to {}", path.display());
                    }
                    let w = writer.as_mut().unwrap();
                    w.write(frame.ts, &frame.data)?;
                    w.flush()?;
                }
                for e in decoder.feed(frame.ts, frame.linktype, &frame.data) {
                    print(&e);
                }
                if let Some(filter) = decoder.take_filter_change() {
                    cap.set_filter(filter);
                }
            }
        }
        _ => usage(),
    }
    Ok(())
}
