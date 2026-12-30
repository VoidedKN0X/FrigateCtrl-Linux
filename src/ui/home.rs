// SPDX-License-Identifier: GPL-3.0-only
//! The tabs on the floating pill tab bar (MainActivity.kt HomeScreen): Cameras, Explore, Exports and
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
    // (Else a screen reader says only the initials.)
    b.update_property(&[gtk::accessible::Property::Label(t("Account and settings"))]);
    let w = win.clone();
    b.connect_clicked(move |_| w.push(&you::page(&w)));
    b
}

/// The title block of a tab: mono label, big title and an optional status line under it.
pub fn tab_title(label: &str, title: &str) -> (gtk::Box, gtk::Box) {
    let b = util::vbox(6);
    b.add_css_class("tab-title");
    b.append(&util::section_label(label));
    // TabTitle: headlineSmall, semibold.
    b.append(&util::label(title, &["tab-title-text"]));
    let sub = util::vbox(2);
    b.append(&sub);
    (b, sub)
}

/// The floating tab bar (CtrlBottomBar): a pill only as wide as its tabs, centred, in the see-through
/// bar tone with a thin edge and a soft shadow. The selected tab is a soft pill of a deeper accent tone
/// with its icon and name; the others show just their icon.
fn tab_bar(stack: &adw::ViewStack, tabs: &[(&'static str, &'static str, &'static str)]) -> gtk::Box {
    let bar = util::hbox(2);
    bar.add_css_class("ctrl-tabbar");
    bar.set_halign(gtk::Align::Center);
    bar.set_valign(gtk::Align::End);
    let mut parts: Vec<(&'static str, gtk::Button, gtk::Image, gtk::Label)> = vec![];
    for (name, title, icon_name) in tabs {
        let img = gtk::Image::from_icon_name(icon_name);
        let label = gtk::Label::builder().label(*title).css_classes(["ctrl-tab-label"]).build();
        let inner = util::hbox(8);
        inner.set_halign(gtk::Align::Center);
        inner.append(&img);
        inner.append(&label);
        let b = gtk::Button::builder().child(&inner).css_classes(["ctrl-tab"]).tooltip_text(*title).build();
        b.update_property(&[gtk::accessible::Property::Label(title)]);
        let (st, n) = (stack.clone(), *name);
        b.connect_clicked(move |_| {
            if st.visible_child_name().as_deref() != Some(n) {
                util::haptic(crate::haptic::TOUCH);
            } else if let Some(page) = st.visible_child() {
                // The tab you are on: back to the top of its list.
                to_top(&page);
            }
            st.set_visible_child_name(n);
        });
        bar.append(&b);
        util::tab_fits(&bar, &label);
        parts.push((name, b, img, label));
    }
    let update = move |st: &adw::ViewStack| {
        let cur = st.visible_child_name();
        for (name, b, img, label) in &parts {
            let sel = cur.as_deref() == Some(*name);
            if sel {
                b.add_css_class("selected");
            } else {
                b.remove_css_class("selected");
            }
            img.set_pixel_size(if sel { 18 } else { 20 });
            label.set_visible(sel);
            b.set_has_tooltip(!sel);
        }
    };
    update(stack);
    stack.connect_visible_child_name_notify(update);
    bar
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let stack = adw::ViewStack::new();
    // (Each tab as high as it needs to be, not as the highest of them.)
    stack.set_vhomogeneous(false);
    let tabs: Vec<(&'static str, &'static str, &'static str, gtk::Widget)> = vec![
        ("cameras", t("Cameras"), "frigate-videocam-symbolic", cameras::view(win)),
        ("explore", t("Explore"), "frigate-explore-symbolic", explore::view(win)),
        ("exports", t("Exports"), "frigate-video-library-symbolic", exports::view(win)),
        ("health", t("Health"), "frigate-monitor-heart-symbolic", health::view(win)),
    ];
    let mut headers = vec![];
    for (name, title, icon, content) in &tabs {
        let h = adw::HeaderBar::builder().css_classes(["tab-header"]).build();
        h.set_show_title(false);
        h.pack_start(&util::wordmark());
        h.pack_end(&profile_button(win));
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&h);
        tv.set_content(Some(content));
        stack.add_titled_with_icon(&tv, Some(name), title, icon);
        headers.push(h);
    }
    let names: Vec<(&'static str, &'static str, &'static str)> = tabs.iter().map(|(n, t, i, _)| (*n, *t, *i)).collect();
    let bar = tab_bar(&stack, &names);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    // The bar floats over the page with the page blurred behind it (blurbar.rs), as in the other Ctrl
    // apps: unblurred, camera pictures and list rows showed sharp through the bar and its icons were
    // hard to read.
    let bar = crate::ui::blurbar::BlurBar::new(&bar, &stack, 999.0, false);
    bar.set_halign(gtk::Align::Center);
    bar.set_valign(gtk::Align::End);
    overlay.add_overlay(&bar);
    crate::ui::room::bar(win.widget(), &bar);
    // The open tab's list scrolls under the bar: the bar follows it with the blur it has and blurs
    // again when it stops (blurbar's tracker), instead of a GPU round trip every frame.
    {
        let st = stack.clone();
        let cache: std::cell::RefCell<Option<(String, gtk::glib::WeakRef<gtk::ScrolledWindow>)>> = Default::default();
        bar.set_tracker(move || {
            let name = st.visible_child_name()?.to_string();
            // Explore's long list: blurring the whole page again every half second took longer than
            // the strip under the bar in every frame.
            if name == "explore" {
                return None;
            }
            let known = cache.borrow().as_ref().filter(|(n, _)| *n == name).and_then(|(_, w)| w.upgrade()).filter(|sw| sw.is_mapped());
            let sw = match known {
                Some(sw) => sw,
                None => {
                    let sw = vertical_scroller(&st.visible_child()?)?;
                    cache.replace(Some((name.clone(), sw.downgrade())));
                    sw
                }
            };
            let key = name.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64));
            Some((0.0, -sw.vadjustment().value(), key))
        });
    }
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
    if let Ok(tab) = crate::test_env("FRIGATECTRL_TAB") {
        stack.set_visible_child_name(&tab);
    }
    if let Ok(p) = crate::test_env("FRIGATECTRL_PAGE") {
        let w = win.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || crate::ui::debug_page(&w, &p));
    }
    // FRIGATECTRL_TEST_SOAK=<secs> (test builds): every few seconds the next tab or screen, for long runs.
    #[cfg(feature = "testhooks")]
    {
        let steps = ["cameras", "explore", "faces", "exports", "health", "you", "settings", "notifications", "camera:front_door", "history:front_door", "wall:", "birdseye", "motion:driveway", "camera:garden"]
            .into_iter()
            .map(|t| {
                let w = win.clone();
                (t, std::rc::Rc::new(move || crate::ui::debug_page(&w, t)) as std::rc::Rc<dyn Fn()>)
            })
            .collect();
        crate::ui::soak::start(win.widget(), "FRIGATECTRL_TEST_SOAK", "FRIGATECTRL_TEST_FONT", steps);
        // FRIGATECTRL_TEST_FRAMES=12: after 12 s, scrolls the longest visible list for 4 s and prints the frame times.
        crate::ui::frametest::schedule(win.widget(), "FRIGATECTRL_TEST_FRAMES");
    }
    adw::NavigationPage::builder().title("FrigateCtrl").tag("home").child(&overlay).build()
}
/// The first list on screen that scrolls up and down in `w`.
fn vertical_scroller(w: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
    if let Some(sw) = w.downcast_ref::<gtk::ScrolledWindow>() {
        if sw.is_mapped() && sw.vscrollbar_policy() != gtk::PolicyType::Never {
            return Some(sw.clone());
        }
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        if ch.is_mapped() {
            if let Some(sw) = vertical_scroller(&ch) {
                return Some(sw);
            }
        }
        c = ch.next_sibling();
    }
    None
}

/// Scrolls the tab's main list back to its top (a tap on the tab that is already open): the first
/// scrolled list on screen under `page` that isn't at its top. Animated over a quarter of a second;
/// at once when animations are off or the way is long. At the top already: nothing happens.
///
/// A tab with no scrolled list under it at all says so in the log: either it is one fixed page, or the
/// handler was given a stack that doesn't hold the tabs' pages and does nothing (MapsCtrl 1.0.11).
fn to_top(page: &gtk::Widget) {
    use adw::prelude::*;
    let mut lists = 0;
    let mut queue = std::collections::VecDeque::from([page.clone()]);
    while let Some(w) = queue.pop_front() {
        if !w.is_mapped() {
            continue;
        }
        if let Some(sc) = w.downcast_ref::<gtk::ScrolledWindow>() {
            lists += 1;
            let adj = sc.vadjustment();
            let from = adj.value();
            if from > adj.lower() {
                let animate = gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations()) && from - adj.lower() < 20.0 * adj.page_size().max(1.0);
                if animate {
                    let (a2, to) = (adj.clone(), adj.lower());
                    let target = adw::CallbackAnimationTarget::new(move |v| a2.set_value(v));
                    adw::TimedAnimation::builder().widget(sc).value_from(from).value_to(to).duration(250).easing(adw::Easing::EaseOutCubic).target(&target).build().play();
                } else {
                    adj.set_value(adj.lower());
                }
                return;
            }
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            c = x.next_sibling();
            queue.push_back(x);
        }
    }
    if lists == 0 {
        gtk::glib::g_warning!("tab-to-top", "no scrolled list under the open tab: nothing to scroll");
    }
}
