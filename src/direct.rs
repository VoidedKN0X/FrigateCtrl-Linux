// SPDX-License-Identifier: GPL-3.0-only
//! Playing from the app's own server on 127.0.0.1 with a proxy set on the phone (http_proxy). GStreamer sends every
//! address there, also this one, and doesn't look at no_proxy: nothing played. Only our own address goes past the
//! proxy; everything else keeps it. The same file in every app that needs it (~/ctrl-tools/linux-shared/direct.rs).

use gst::prelude::*;

const OWN: &str = "127.0.0.1";

/// The first thing in main(), while there is one thread only: our own address is one without a proxy.
pub fn keep() {
    if !["http_proxy", "HTTP_PROXY", "all_proxy", "ALL_PROXY"].iter().any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty())) {
        return;
    }
    // (Whoever reads these takes the first one there is: each one that is there gets it, or a list of the user's
    // would no longer count.)
    let there: Vec<&str> = ["no_proxy", "NO_PROXY"].into_iter().filter(|k| std::env::var_os(k).is_some()).collect();
    for k in if there.is_empty() { vec!["no_proxy"] } else { there } {
        // (Not readable as text: left as it is.)
        let Ok(list) = std::env::var(k).or_else(|e| if e == std::env::VarError::NotPresent { Ok(String::new()) } else { Err(e) }) else { continue };
        // SAFETY: no other thread is there yet that could read the environment.
        unsafe { std::env::set_var(k, with_own(&list)) };
    }
}

fn with_own(list: &str) -> String {
    match list.trim().trim_end_matches(',') {
        "" => OWN.into(),
        // (No proxy at all; some readers only take it when it stands alone.)
        "*" => "*".into(),
        l if l.split(',').any(|x| x.trim() == OWN) => l.into(),
        l => format!("{l},{OWN}"),
    }
}

/// From playbin's "source-setup": our own address is asked for directly.
pub fn source(src: &gst::Element) {
    if src.find_property("proxy").is_none() || src.find_property("location").is_none() {
        return;
    }
    if src.property::<Option<String>>("location").is_some_and(|l| l.starts_with(&format!("http://{OWN}:"))) {
        // (Empty isn't "none": it then goes by the phone's proxy settings, and these know no_proxy.)
        src.set_property("proxy", "");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn list() {
        assert_eq!(with_own(""), "127.0.0.1");
        assert_eq!(with_own("*"), "*");
        assert_eq!(with_own("example.org, "), "example.org,127.0.0.1");
        assert_eq!(with_own("example.org, 127.0.0.1"), "example.org, 127.0.0.1");
        assert_eq!(with_own("127.0.0.10"), "127.0.0.10,127.0.0.1");
    }

    /// Two seconds of silence, mono, 8000 a second.
    fn wav() -> Vec<u8> {
        let n = 32_000u32;
        let mut b = b"RIFF".to_vec();
        b.extend((36 + n).to_le_bytes());
        b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        b.extend(8000u32.to_le_bytes());
        b.extend(16000u32.to_le_bytes());
        b.extend(b"\x02\0\x10\0data");
        b.extend(n.to_le_bytes());
        b.resize(b.len() + n as usize, 0);
        b
    }

    /// In a process of its own (below): does it play from our own address?
    #[test]
    #[ignore]
    fn plays_child() {
        if std::env::var_os("DIRECT_REPAIRED").is_some() {
            keep();
        }
        gst::init().unwrap();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut got = [0u8; 4096];
                let _ = s.read(&mut got);
                let b = wav();
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: audio/x-wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).as_bytes());
                let _ = s.write_all(&b);
            }
        });
        let pb = gst::ElementFactory::make("playbin").build().unwrap();
        pb.set_property("audio-sink", gst::ElementFactory::make("fakesink").build().unwrap());
        if std::env::var_os("DIRECT_REPAIRED").is_some() {
            pb.connect("source-setup", false, |a| {
                source(&a[1].get::<gst::Element>().unwrap());
                None
            });
        }
        pb.set_property("uri", format!("http://127.0.0.1:{port}/a.wav"));
        let _ = pb.set_state(gst::State::Paused);
        let end = pb.bus().unwrap().timed_pop_filtered(gst::ClockTime::from_seconds(20), &[gst::MessageType::Error, gst::MessageType::AsyncDone]);
        let _ = pb.set_state(gst::State::Null);
        println!("RESULT {}", if end.is_some_and(|m| m.type_() == gst::MessageType::AsyncDone) { "plays" } else { "silent" });
    }

    #[test]
    fn plays_past_a_closed_proxy() {
        gst::init().unwrap();
        if ["souphttpsrc", "wavparse"].iter().any(|e| gst::ElementFactory::find(e).is_none()) {
            return eprintln!("not tried: GStreamer's web source isn't here");
        }
        let run = |repaired: bool, extra: &[(&str, &str)]| {
            let me = format!("{}::plays_child", module_path!().split_once("::").unwrap().1);
            let mut c = std::process::Command::new(std::env::current_exe().unwrap());
            c.args(["--exact", &me, "--ignored", "--nocapture"]).env_remove("no_proxy").env_remove("NO_PROXY").env_remove("DIRECT_REPAIRED");
            for k in ["http_proxy", "HTTP_PROXY", "https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"] {
                c.env(k, "http://127.0.0.1:9");
            }
            if repaired {
                c.env("DIRECT_REPAIRED", "1");
            }
            c.envs(extra.iter().copied());
            String::from_utf8_lossy(&c.output().unwrap().stdout).split_once("RESULT ").map(|x| x.1.split_whitespace().next().unwrap().to_string())
        };
        if run(false, &[]).as_deref() != Some("silent") {
            eprintln!("note: it also plays without the repair; GStreamer has changed and this file may go");
        }
        assert_eq!(run(true, &[]).as_deref(), Some("plays"));
        assert_eq!(run(true, &[("NO_PROXY", "example.org")]).as_deref(), Some("plays"));
        assert_eq!(run(true, &[("no_proxy", "example.org"), ("NO_PROXY", "example.net")]).as_deref(), Some("plays"));
    }
}
