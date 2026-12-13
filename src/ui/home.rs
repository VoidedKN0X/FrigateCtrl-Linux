// SPDX-License-Identifier: GPL-3.0-only
//! The tabs on the floating glass bar (MainActivity.kt HomeScreen): Cameras, Explore, Exports and
//! Health, with your profile picture at the top right opening You.

use adw::prelude::*;

use crate::data::session;
use crate::i18n::t;
use crate::ui::window::Window;
use crate::ui::{cameras, explore, exports, health, util, you};

/// The profile picture: the first letter of your Frigate login (a person without one), with the
/// accent dot while a server is set up. Opens You.
pub fn profile_button(win: &Window) -> gtk::Button {
    let s = session::server();
    let initial: String = s.username.trim().chars().take(1).collect::<String>().to_uppercase();
    let ov = gtk::Overlay::new();
    let face = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    face.add_css_class("profile-face");
    if initial.is_empty() {
        let i = gtk::Image::from_icon_name("avatar-default-symbolic");
        i.set_hexpand(true);
        face.append(&i);
    } else {
        let l = gtk::Label::new(Some(&initial));
        l.set_hexpand(true);
        face.append(&l);
    }
    ov.set_child(Some(&face));
    if session::configured() {
        let d = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        d.add_css_class("profile-dot");
        d.set_halign(gtk::Align::End);
        d.set_valign(gtk::Align::End);
        ov.add_overlay(&d);
    }
    let b = gtk::Button::builder().child(&ov).css_classes(["flat", "profile-button"]).tooltip_text(t("Account and settings")).build();
    let w = win.clone();
    b.connect_clicked(move |_| w.push(&you::page(&w)));
    b
}

/// The title block of a tab: mono label, big title and an optional status line under it.
pub fn tab_title(label: &str, title: &str) -> (gtk::Box, gtk::Box) {
    let b = util::vbox(6);
    b.add_css_class("tab-title");
    b.append(&util::section_label(label));
    b.append(&util::label(title, &["title-2"]));
    let sub = util::vbox(2);
    b.append(&sub);
    (b, sub)
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let stack = adw::ViewStack::new();
    let tabs: Vec<(&str, &str, &str, gtk::Widget)> = vec![
        ("cameras", t("Cameras"), "frigate-videocam-symbolic", cameras::view(win)),
        ("explore", t("Explore"), "frigate-explore-symbolic", explore::view(win)),
        ("exports", t("Exports"), "frigate-video-library-symbolic", exports::view(win)),
        ("health", t("Health"), "frigate-monitor-heart-symbolic", health::view(win)),
    ];
    let mut headers = vec![];
    for (name, title, icon, content) in &tabs {
        let h = adw::HeaderBar::new();
        h.set_show_title(false);
        h.pack_start(&util::wordmark());
        h.pack_end(&profile_button(win));
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&h);
        tv.set_content(Some(content));
        stack.add_titled_with_icon(&tv, Some(name), title, icon);
        headers.push(h);
    }
    let switcher = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Narrow).build();
    let bar = util::hbox(0);
    bar.add_css_class("ctrl-tabbar");
    bar.set_halign(gtk::Align::Center);
    bar.set_valign(gtk::Align::End);
    bar.append(&switcher);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    overlay.add_overlay(&bar);
    // Tablets and landscape: the tabs move to the header, the floating bar goes.
    let wide = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MinWidth, 700.0, adw::LengthUnit::Sp));
    wide.add_setter(&bar, "visible", Some(&false.to_value()));
    for h in &headers {
        let top = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Wide).visible(false).build();
        h.set_title_widget(Some(&top));
        h.set_show_title(true);
        wide.add_setter(&top, "visible", Some(&true.to_value()));
    }
    win.widget().add_breakpoint(wide);
    win.set_tabs(Some(stack.clone()));
    // Back on another tab goes to Cameras first (as on Android).
    let s2 = stack.clone();
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, k, _, m| {
        if (k == gtk::gdk::Key::Escape || (k == gtk::gdk::Key::Left && m.contains(gtk::gdk::ModifierType::ALT_MASK))) && s2.visible_child_name().as_deref() != Some("cameras") {
            s2.set_visible_child_name("cameras");
            return gtk::glib::Propagation::Stop;
        }
        gtk::glib::Propagation::Proceed
    });
    overlay.add_controller(keys);
    // For checking screens on a device: FRIGATECTRL_TAB=health, FRIGATECTRL_PAGE=you|settings|…
    if let Ok(tab) = std::env::var("FRIGATECTRL_TAB") {
        stack.set_visible_child_name(&tab);
    }
    if let Ok(p) = std::env::var("FRIGATECTRL_PAGE") {
        let w = win.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || crate::ui::debug_page(&w, &p));
    }
    adw::NavigationPage::builder().title("FrigateCtrl").tag("home").child(&overlay).build()
}
