// SPDX-License-Identifier: GPL-3.0-only
//! The You page (YouScreen.kt), opened from the profile picture: who you're logged in as on which
//! Frigate server, the server and login, the way into Settings, logging out, and the About section
//! every Ctrl app ends with.

use adw::prelude::*;

use crate::api::{frigate, tls};
use crate::data::session;
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::util;
use crate::ui::window::Window;

const SPONSOR_URL: &str = "https://github.com/sponsors/VoidedKN0X";
const REPO_URL: &str = "https://github.com/VoidedKN0X/FrigateCtrl-Linux";
const ISSUES_URL: &str = "https://github.com/VoidedKN0X/FrigateCtrl-Linux/issues";
const LICENCE_URL: &str = "https://www.gnu.org/licenses/gpl-3.0.html";

pub fn page(win: &Window) -> adw::NavigationPage {
    let s = session::server();
    let col = util::vbox(18);
    util::margins(&col, 12, 16, 32);
    // Account: the accent picture, who you are and where.
    let acc = util::hbox(16);
    let face = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    face.add_css_class("you-face");
    face.set_valign(gtk::Align::Center);
    face.set_hexpand(false); // (the letter in it asks for the width: sideways it became a wide bar)
    let initial: String = s.username.trim().chars().take(1).collect::<String>().to_uppercase();
    if initial.is_empty() {
        let i = gtk::Image::from_icon_name("avatar-default-symbolic");
        i.set_pixel_size(32);
        i.set_hexpand(true);
        face.append(&i);
    } else {
        let l = gtk::Label::new(Some(&initial));
        l.set_hexpand(true);
        face.append(&l);
    }
    acc.append(&face);
    let who = util::vbox(4);
    who.set_valign(gtk::Align::Center);
    who.set_hexpand(true);
    let host = s.host();
    let name = if !s.username.trim().is_empty() { s.username.trim().to_string() } else if host.is_empty() { t("Not set").to_string() } else { host.clone() };
    who.append(&util::line(&name, &["you-name"]));
    let sub = util::label("", &["mono", "dim-label"]);
    let first = if !s.username.trim().is_empty() { host.clone() } else { t("No login").to_string() };
    sub.set_text(&first);
    who.append(&sub);
    acc.append(&who);
    col.append(&acc);
    let (sub2, first2) = (sub.clone(), first.clone());
    rt::spawn_local(async move {
        if let Some(v) = rt::run(frigate::version()).await {
            sub2.set_text(&format!("{first2}{}{}", t(" · "), f("Frigate {a0}", &[("a0", &v as &dyn std::fmt::Display)])));
        }
    });
    // Server.
    let g = util::group(Some(t("Server")));
    let mut subtitle = if s.base_url.is_empty() { t("Not set").to_string() } else { s.base_url.clone() };
    if s.is_http() {
        subtitle.push('\n');
        subtitle.push_str(t("Not encrypted (HTTP)"));
    } else if s.allow_insecure && !s.pinned_cert.is_empty() {
        let short: String = tls::pretty(&s.pinned_cert).chars().take(23).collect();
        subtitle.push('\n');
        subtitle.push_str(&f("Pinned certificate SHA-256 {a0}…", &[("a0", &short as &dyn std::fmt::Display)]));
    }
    let w = win.clone();
    g.add(&util::nav_row(Some("network-server-symbolic"), t("Server & login"), Some(&subtitle), move || w.show_setup(true)));
    col.append(&g);
    // App.
    let g = util::group(Some(t("App")));
    let w = win.clone();
    g.add(&util::nav_row(Some("frigate-tune-symbolic"), t("Settings"), Some(t("Appearance, privacy and security, cameras, live view and history")), move || w.push(&crate::ui::settings::page(&w))));
    let out = adw::ActionRow::builder().title(t("Log out")).activatable(true).build();
    out.add_css_class("error");
    out.add_prefix(&util::row_tile("system-log-out-symbolic"));
    let w = win.clone();
    out.connect_activated(move |_| {
        let w = w.clone();
        util::confirm(t("Log out?"), Some(t("The server address and saved login will be removed from this phone, and the app lock is turned off.")), t("Log out"), true, move || w.log_out());
    });
    g.add(&out);
    col.append(&g);
    // About.
    let g = util::group(Some(t("About")));
    g.add(&util::nav_row(Some("frigate-bug-symbolic"), t("Report a bug"), Some(t("Found a problem or have an idea? Open an issue on GitHub")), || util::open_url(ISSUES_URL)));
    g.add(&util::nav_row(Some("frigate-code-symbolic"), t("Source code"), Some("github.com/VoidedKN0X/FrigateCtrl-Linux"), || util::open_url(REPO_URL)));
    g.add(&util::nav_row(Some("frigate-licence-symbolic"), t("Licence"), Some(t("GNU General Public License v3.0")), || util::open_url(LICENCE_URL)));
    col.append(&g);
    // Support, accent-filled at the bottom like every Ctrl app's profile page.
    let sup = util::icon_text_button("frigate-heart-symbolic", t("Support FrigateCtrl"), &["suggested-action", "big-button"]);
    sup.connect_clicked(|_| util::open_url(SPONSOR_URL));
    col.append(&sup);
    let st = util::label(t("FrigateCtrl is free and open source. Sponsor development on GitHub"), &["caption", "dim-label"]);
    st.set_justify(gtk::Justification::Center);
    st.set_xalign(0.5);
    col.append(&st);
    let ft = util::label(&f("FrigateCtrl {a0} · VKNXWorks", &[("a0", &env!("CARGO_PKG_VERSION") as &dyn std::fmt::Display)]).to_uppercase(), &["ctrl-label"]);
    ft.set_xalign(0.5);
    col.append(&ft);
    let sf = util::label(t("TELEMETRY-FREE · LINUX · ARM64"), &["ctrl-label"]);
    sf.set_xalign(0.5);
    col.append(&sf);
    // Close button and a centred mono label, as in every Ctrl app's profile page.
    let bar = util::BackBar::new("");
    bar.title.set_visible(false);
    bar.back.set_icon_name("window-close-symbolic");
    let title = util::section_label(t("You"));
    title.set_wrap(false); // (One word: with large text it broke in two.)
    bar.hb.set_title_widget(Some(&title));
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&bar.hb);
    tv.set_content(Some(&util::scroll(&util::clamp(&col))));
    adw::NavigationPage::builder().title(t("You")).child(&tv).build()
}
