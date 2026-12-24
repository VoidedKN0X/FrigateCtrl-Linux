// SPDX-License-Identifier: GPL-3.0-only
//! Alert notifications (NotificationsScreen.kt): the background check, instant alerts through your
//! own ntfy server, the filters (cameras, objects, alerts or detections, quiet hours), snoozed
//! cameras, and "Alerts while locked" with the app lock on.

use adw::prelude::*;
use gtk::{gio, glib};

use crate::api::{self, frigate};
use crate::data::{lock, prefs, session};
use crate::i18n::{f, pf, t};
use crate::notify::{self, PushStatus};
use crate::rt;
use crate::ui::util;
use crate::ui::window::Window;

fn rebuild(win: &Window) {
    let w = win.clone();
    glib::idle_add_local_once(move || {
        if w.nav().visible_page().and_then(|p| p.tag()).as_deref() == Some("notifications") {
            w.pop();
            w.nav().push(&page(&w));
        }
    });
}

fn footer(text: &str) -> gtk::Label {
    let l = util::label(text, &["caption", "dim-label"]);
    util::margins(&l, 0, 12, 0);
    l
}

fn interval_label(m: u32) -> String {
    if m < 60 { f("Every {a0} min", &[("a0", &m as &dyn std::fmt::Display)]) } else { pf((m / 60) as i64, "Every hour", "Every {a0} hours", &[("a0", &(m / 60) as &dyn std::fmt::Display)]) }
}

fn last_check_text(enabled: bool) -> String {
    let last = notify::last_check();
    if !enabled {
        t("Off: FrigateCtrl doesn't check anything in the background.").to_string()
    } else if last <= 0 {
        t("Not checked yet. Only alerts from the moment you turned this on are notified.").to_string()
    } else {
        let ago = prefs::now_s() - last;
        let rel = if ago < 60 {
            t("just now").to_string()
        } else if ago < 3600 {
            f("{a0} min ago", &[("a0", &(ago / 60) as &dyn std::fmt::Display)])
        } else {
            util::fmt_time(last as f64, "%e %b, %H:%M").trim().to_string()
        };
        f("Last checked {a0}.", &[("a0", &rel as &dyn std::fmt::Display)])
    }
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let p = prefs::load();
    let col = util::vbox(18);
    util::margins(&col, 12, 16, 40);
    col.append(&util::label(t("FrigateCtrl checks your Frigate server in the background and notifies you about new alerts, with the snapshot, camera, what was seen and when. A push through your own ntfy server can make that instant. Nothing goes through anyone else's servers."), &["dim-label"]));
    // Alerts.
    let b = util::vbox(8);
    let g = util::group(Some(t("Alerts")));
    let w = win.clone();
    g.add(&util::switch_row(Some("frigate-bell-symbolic"), t("Alert notifications"), Some(t("New alerts from Frigate, with the snapshot. Tap one to open it in History")), p.notify_enabled, move |on| {
        if on {
            // Only what happens from now on: no flood of the last hours' alerts.
            notify::reset_check_state();
            prefs::update(|p| p.notify_enabled = true);
        } else {
            prefs::update(|p| {
                p.notify_enabled = false;
                p.notify_push = false;
                p.push_endpoint = None;
            });
        }
        notify::schedule();
        rebuild(&w);
    }));
    g.add(&util::choice_row(Some("frigate-bell-symbolic"), t("Notify about"), &[t("Alerts only"), t("Alerts and detections")], p.notify_detections as u32, |i| {
        prefs::update(|p| p.notify_detections = i == 1);
    }));
    let every = [15u32, 30, 60, 120, 360];
    let labels: Vec<String> = every.iter().map(|m| interval_label(*m)).collect();
    let lrefs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
    g.add(&util::choice_row(Some("alarm-symbolic"), t("Background check"), &lrefs, every.iter().position(|x| *x == p.notify_interval).unwrap_or(0) as u32, move |i| {
        prefs::update(|p| p.notify_interval = every[i as usize]);
        notify::schedule();
    }));
    g.add(&util::nav_row(Some("frigate-tune-symbolic"), t("Sound and importance"), Some(t("Sound, banners and the lock screen for FrigateCtrl's alerts are set in the phone's notification settings")), || {
        crate::ui::lock::expect_return();
        let _ = gio::AppInfo::create_from_commandline("gnome-control-center notifications", None, gio::AppInfoCreateFlags::NONE).and_then(|a| a.launch(&[], gio::AppLaunchContext::NONE));
    }));
    let w = win.clone();
    let test = util::nav_row(Some("mail-send-symbolic"), t("Send a test notification"), Some(t("Shows what an alert looks like, with a picture from one of your cameras")), move || {
        let _ = &w;
        rt::spawn_local(async {
            let cam = rt::run(async { frigate::cameras().await.ok().and_then(|l| l.into_iter().next()).map(|c| c.name) }).await;
            notify::send_test(cam);
        });
    });
    g.add(&test);
    b.append(&g);
    b.append(&footer(&last_check_text(p.notify_enabled)));
    b.append(&footer(t("FrigateCtrl checks while it runs; it starts hidden when you log in to the phone, so checks go on with the window closed. For instant alerts, also turn on push through ntfy below.")));
    col.append(&b);
    // Run in the background (the window closed: checks, push, NtfyCtrl's wake-ups).
    let b = util::vbox(8);
    let g = util::group(None);
    let w = win.clone();
    g.add(&util::switch_row(Some("alarm-symbolic"), t("Run in the background"), Some(t("Keeps FrigateCtrl running after you close it, and starts it when you log in")), p.run_in_background, move |on| {
        prefs::update(|p| p.run_in_background = on);
        notify::schedule();
        rebuild(&w);
    }));
    b.append(&g);
    b.append(&footer(t("Off: FrigateCtrl stops when you close it and doesn't start when you log in, so alerts are only notified while it's open.")));
    col.append(&b);
    // Quiet hours.
    let b = util::vbox(8);
    let g = util::group(Some(t("Quiet hours")));
    let w = win.clone();
    g.add(&util::switch_row(Some("weather-clear-night-symbolic"), t("Quiet hours"), Some(t("Alerts still arrive, without sound or vibration")), p.quiet_hours, move |on| {
        prefs::update(|p| p.quiet_hours = on);
        rebuild(&w);
    }));
    if p.quiet_hours {
        let hours: Vec<String> = (0..24).map(|h| format!("{h:02}:00")).collect();
        let hrefs: Vec<&str> = hours.iter().map(|s| s.as_str()).collect();
        g.add(&util::choice_row(None, t("From"), &hrefs, p.quiet_from.min(23), |i| {
            prefs::update(|p| p.quiet_from = i);
        }));
        g.add(&util::choice_row(None, t("Until"), &hrefs, p.quiet_to.min(23), |i| {
            prefs::update(|p| p.quiet_to = i);
        }));
    }
    b.append(&g);
    b.append(&footer(t("Uses your phone's time. A range such as 23:00 to 07:00 runs past midnight.")));
    col.append(&b);
    // Snoozed cameras: tap one to end its snooze now.
    let snoozed = p.active_snoozes();
    if !snoozed.is_empty() {
        let b = util::vbox(8);
        let g = util::group(Some(t("Snoozed cameras")));
        for (cam, until) in snoozed {
            let w = win.clone();
            g.add(&util::nav_row(Some("frigate-videocam-symbolic"), &session::pretty(&cam), Some(&f("No notifications until {a0}. Tap to end the snooze.", &[("a0", &util::fmt_time(until as f64, "%H:%M") as &dyn std::fmt::Display)])), move || {
                prefs::update(|p| {
                    p.snoozed.remove(&cam);
                });
                rebuild(&w);
            }));
        }
        b.append(&g);
        b.append(&footer(t("Snoozing is only about notifications on this phone. Frigate keeps recording and the alerts still show in History.")));
        col.append(&b);
    }
    // Cameras and objects, loaded from the server.
    let filters = util::vbox(18);
    col.append(&filters);
    rt::spawn_local(async move {
        let (cams, labels) = rt::run(async { (frigate::cameras().await.map(|l| l.into_iter().map(|c| c.name).collect::<Vec<_>>()).unwrap_or_default(), frigate::labels().await) }).await;
        let p = prefs::load();
        if !cams.is_empty() {
            let b = util::vbox(8);
            let g = util::group(Some(t("Cameras")));
            for c in cams {
                let c2 = c.clone();
                g.add(&util::switch_row(Some("frigate-videocam-symbolic"), &session::pretty(&c), None, !p.muted_cameras.contains(&c), move |on| {
                    prefs::update(|p| {
                        if on {
                            p.muted_cameras.remove(&c2);
                        } else {
                            p.muted_cameras.insert(c2.clone());
                        }
                    });
                }));
            }
            b.append(&g);
            b.append(&footer(t("Cameras that are switched off here never notify. New cameras notify until you switch them off.")));
            filters.append(&b);
        }
        if !labels.is_empty() {
            let b = util::vbox(8);
            let g = util::group(Some(t("Objects")));
            for l in labels {
                let l2 = l.clone();
                g.add(&util::switch_row(Some("frigate-tag-symbolic"), &session::pretty(&l), None, !p.muted_labels.contains(&l), move |on| {
                    prefs::update(|p| {
                        if on {
                            p.muted_labels.remove(&l2);
                        } else {
                            p.muted_labels.insert(l2.clone());
                        }
                    });
                }));
            }
            b.append(&g);
            b.append(&footer(t("An alert only notifies if at least one of the objects in it is switched on here. Audio labels count too.")));
            filters.append(&b);
        }
    });
    // Push through ntfy.
    col.append(&push_section(win, &p));
    // With the app lock on: alerts while locked.
    if lock::enabled() {
        let b = util::vbox(8);
        let g = util::group(Some(t("Privacy and security")));
        let w = win.clone();
        g.add(&util::switch_row(Some("system-lock-screen-symbolic"), t("Alerts while locked"), Some(t("The background check can sign in while FrigateCtrl is locked")), p.alerts_while_locked, move |on| {
            let w = w.clone();
            rt::spawn_local(async move {
                if !rt::run(session::set_alerts_while_locked(on)).await {
                    util::toast(t("This phone's keyring didn't answer, so nothing was changed. Try again."));
                }
                rebuild(&w);
            });
        }));
        b.append(&g);
        b.append(&footer(t("Off (most secure): your login is also encrypted with your app PIN, and alerts wait until you unlock FrigateCtrl. On: your login is encrypted with the phone's key only, so alerts arrive while the app is locked, without the camera picture until you unlock.")));
        col.append(&b);
    }
    let (page, _) = util::page(t("Notifications"), &util::scroll(&util::clamp(&col)));
    page.set_tag(Some("notifications"));
    // The push status changes on its own: drawn again while shown.
    let w = win.clone();
    let last = std::cell::Cell::new(notify::push_status());
    let pg = page.downgrade();
    glib::timeout_add_seconds_local(2, move || {
        let Some(pg) = pg.upgrade() else { return glib::ControlFlow::Break };
        let now = notify::push_status();
        if now != last.get() && pg.is_mapped() {
            last.set(now);
            rebuild(&w);
        }
        glib::ControlFlow::Continue
    });
    page
}

fn push_section(win: &Window, p: &prefs::Prefs) -> gtk::Widget {
    let b = util::vbox(8);
    let g = util::group(Some(t("Push through ntfy")));
    let w = win.clone();
    let sw = util::switch_row(Some("frigate-bolt-symbolic"), t("Instant alerts with ntfy"), Some(t("A push from your ntfy server wakes FrigateCtrl up, and it checks Frigate right away")), p.notify_push, move |on| {
        prefs::update(|p| {
            p.notify_push = on;
            if on {
                if p.push_endpoint.is_none() {
                    p.push_endpoint = Some(notify::new_endpoint(&p.push_server));
                }
            } else {
                p.push_endpoint = None;
                p.push_last = 0;
            }
        });
        notify::schedule();
        rebuild(&w);
    });
    sw.set_sensitive(p.notify_enabled);
    g.add(&sw);
    if !p.notify_push {
        // The ntfy server to use (ntfy.sh, or your own).
        let e = adw::EntryRow::builder().title(t("ntfy server")).text(&p.push_server).show_apply_button(true).build();
        e.add_prefix(&util::row_tile("network-server-symbolic"));
        e.connect_apply(|e| {
            let raw = e.text().trim().trim_end_matches('/').to_string();
            let s = if api::has_scheme(&raw) { raw } else { format!("https://{raw}") };
            if url::Url::parse(&s).map(|u| u.host_str().is_some()).unwrap_or(false) {
                prefs::update(|p| p.push_server = s.clone());
                e.set_text(&s);
            }
        });
        e.set_sensitive(p.notify_enabled);
        g.add(&e);
    }
    if let (true, Some(endpoint)) = (p.notify_push, p.push_endpoint.clone()) {
        match notify::push_status() {
            PushStatus::Connecting | PushStatus::Off => g.add(&util::info_row(None, t("Connecting to ntfy…"), None)),
            status => {
                let r = util::info_row(Some("insert-link-symbolic"), t("Push address"), Some(&endpoint));
                let copy = util::icon_button("edit-copy-symbolic", t("Copy push address"));
                copy.set_valign(gtk::Align::Center);
                let e2 = endpoint.clone();
                copy.connect_clicked(move |_| util::copy(&e2));
                r.add_suffix(&copy);
                g.add(&r);
                if status == PushStatus::Unavailable {
                    g.add(&util::info_row(Some("dialog-warning-symbolic"), t("ntfy can't reach its server right now. The address stays the same and background checks keep running."), None));
                } else if p.push_last > 0 {
                    g.add(&util::info_row(None, &f("Last push {a0}", &[("a0", &util::fmt_time(p.push_last as f64, "%e %b, %H:%M").trim().to_string() as &dyn std::fmt::Display)]), None));
                }
            }
        }
        let row = adw::ActionRow::builder().title(t("Send a test push")).subtitle(t("Posts to your push address, like your forwarder will; FrigateCtrl then checks Frigate")).activatable(true).build();
        row.add_prefix(&util::row_tile("mail-send-symbolic"));
        row.connect_activated(move |_| {
            let e = endpoint.clone();
            rt::spawn_local(async move {
                let ok = rt::run(notify::send_test_push(e)).await;
                util::toast(if ok { t("Sent. FrigateCtrl checks Frigate when it arrives.") } else { t("Couldn't reach the push address. Is your ntfy server reachable from this phone?") });
            });
        });
        g.add(&row);
    }
    b.append(&g);
    b.append(&footer(t("Frigate can't send to ntfy by itself: a Home Assistant automation or an MQTT-to-ntfy bridge forwards Frigate's frigate/reviews messages to the address above (see the README). The push only wakes the app; the alert itself always comes from your Frigate server. Without it, the background check still works.")));
    b.upcast()
}
