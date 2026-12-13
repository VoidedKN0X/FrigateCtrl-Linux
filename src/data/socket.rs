// SPDX-License-Identifier: GPL-3.0-only
//! Frigate's websocket (/ws), the channel its web UI uses (FrigateSocket.kt):
//!  - PTZ: "<camera>/ptz" with MOVE_UP/DOWN/LEFT/RIGHT, ZOOM_IN/OUT, FOCUS_IN/OUT, STOP, preset_<name>
//!  - switches: "<camera>/<feature>/set" ON|OFF, answered on "<camera>/<feature>/state"
//!  - "onConnect" makes Frigate publish "camera_activity" with every camera's current settings
//!  - "profile/set" switches the server's profile (Frigate 0.18)

use serde_json::{Value, json};

use crate::api::{J, ws};
use crate::rt;

pub struct Socket {
    tx: async_channel::Sender<String>,
    _guard: rt::TaskGuard,
}

enum In {
    Message(String, String),
    Down,
}

impl Socket {
    /// Connects; `on_message(topic, payload)` runs on the main loop, `on_down` when the link drops.
    pub fn connect(on_message: impl Fn(&str, &str) + 'static, on_down: impl Fn() + 'static) -> Socket {
        let (tx, rx) = async_channel::unbounded::<String>();
        let guard = rt::forward(
            move || {
                let (itx, irx) = async_channel::unbounded::<In>();
                rt::rt().spawn(async move {
                    let Ok((mut r, mut w)) = ws::connect("/ws").await else {
                        let _ = itx.send(In::Down).await;
                        return;
                    };
                    let reader = {
                        let itx = itx.clone();
                        tokio::spawn(async move {
                            while let Ok(Some(m)) = r.next().await {
                                if let ws::Msg::Text(t) = m {
                                    if let Ok(v) = serde_json::from_str::<Value>(&t) {
                                        let topic = v.s("topic").unwrap_or_default();
                                        let payload = match v.get("payload") {
                                            Some(Value::String(s)) => s.clone(),
                                            Some(other) => other.to_string(),
                                            None => String::new(),
                                        };
                                        let _ = itx.send(In::Message(topic, payload)).await;
                                    }
                                }
                            }
                            let _ = itx.send(In::Down).await;
                        })
                    };
                    let mut ping = tokio::time::interval(std::time::Duration::from_secs(20));
                    loop {
                        tokio::select! {
                            m = rx.recv() => match m {
                                Ok(text) => if w.text(&text).await.is_err() { break },
                                Err(_) => break,
                            },
                            c = w.wait_ctl() => match c {
                                Some((op, p)) => if w.send_ctl(op, &p).await.is_err() || op == 0x8 { break },
                                None => break,
                            },
                            _ = ping.tick() => if w.ping().await.is_err() { break },
                        }
                    }
                    w.close().await;
                    reader.abort();
                });
                irx
            },
            move |m| match m {
                In::Message(t, p) => on_message(&t, &p),
                In::Down => on_down(),
            },
        );
        Socket { tx, _guard: guard }
    }

    pub fn publish(&self, topic: &str, payload: &str) {
        let _ = self.tx.try_send(json!({"topic": topic, "payload": payload, "retain": false}).to_string());
    }

    pub fn ptz(&self, camera: &str, cmd: &str) {
        self.publish(&format!("{camera}/ptz"), cmd);
    }

    /// Asks Frigate for every camera's current settings (answered as "camera_activity").
    pub fn request_state(&self) {
        self.publish("onConnect", "");
    }
}
