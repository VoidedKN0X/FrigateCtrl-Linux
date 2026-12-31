// SPDX-License-Identifier: GPL-3.0-only
//! Building blocks the screens share (CtrlComponents.kt, SettingsKit.kt): loading, errors, actions
//! with a toast, chips, cards, settings-style groups and the Ctrl series headers.

use std::future::Future;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::t;
use crate::rt;
use crate::ui::window::Window;

/// Whether a "⋮" menu inside `w` is open. A list that is made anew takes the open menu with it.
fn menu_open(w: &gtk::Widget) -> bool {
    if let Some(b) = w.downcast_ref::<gtk::MenuButton>() {
        return b.is_active() && b.is_mapped();
    }
    let mut c = w.first_child();
    while let Some(x) = c {
        if menu_open(&x) {
            return true;
        }
        c = x.next_sibling();
    }
    false
}

/// Before `w`'s cards are made anew by themselves: waits until no finger is down and no menu in it is open.
pub async fn at_rest(w: &impl IsA<gtk::Widget>) {
    loop {
        rt::not_mid_tap().await;
        if !menu_open(w.upcast_ref()) {
            return;
        }
        glib::timeout_future(std::time::Duration::from_millis(300)).await;
    }
}

/// An error in words: what the server said, or why it couldn't be reached.
pub fn err_text(e: &anyhow::Error) -> String {
    if let Some(a) = e.downcast_ref::<crate::api::ApiError>() {
        return a.message.clone();
    }
    let s = crate::plain::cause(&format!("{e:#}"));
    if s.is_empty() { t("Something went wrong").into() } else { s }
}

pub fn toast(text: &str) {
    if let Some(w) = Window::current() {
        w.toast(text);
    }
}

pub fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    for c in classes {
        l.add_css_class(c);
    }
    l
}

/// One line, cut with "…" when too long.
pub fn line(text: &str, classes: &[&str]) -> gtk::Label {
    let l = label(text, classes);
    l.set_wrap(false);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l
}

/// Up to three lines when there is no room for one (large text).
pub fn lines(text: &str, classes: &[&str]) -> gtk::Label {
    let l = label(text, classes);
    l.set_lines(3);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l
}

/// A name with its value at the end of the line, or below it when there is no room for both. `outer`: what stands around them.
pub fn name_and_value(name: &gtk::Label, value: &gtk::Label, outer: i32) -> gtk::Box {
    let b = hbox(10);
    b.set_hexpand(true);
    name.set_hexpand(true);
    b.append(name);
    b.append(value);
    let (n, v) = (name.downgrade(), value.downgrade());
    crate::ui::fit::when_sized(&b, move |b, width| {
        let (Some(n), Some(v)) = (n.upgrade(), v.upgrade()) else { return };
        let wide = |l: &gtk::Label| l.measure(gtk::Orientation::Horizontal, -1).1;
        let below = wide(&n) + wide(&v) + 10 > width - outer;
        b.set_orientation(if below { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
        b.set_spacing(if below { 0 } else { 10 });
    });
    b
}

pub fn vbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

pub fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

pub fn margins(w: &impl IsA<gtk::Widget>, top: i32, side: i32, bottom: i32) {
    w.set_margin_top(top);
    w.set_margin_bottom(bottom);
    w.set_margin_start(side);
    w.set_margin_end(side);
}

pub fn button(text: &str, classes: &[&str]) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    super::fit::button(&b);
    for c in classes {
        b.add_css_class(c);
    }
    b
}

/// "Retry": also a password that was refused goes out once more, and a keyring whose question was refused is asked again.
pub fn retry() -> gtk::Button {
    let b = button(t("Retry"), &["suggested-action", "big-button"]);
    b.connect_clicked(|_| {
        crate::refused::start_anew();
        if let Some(w) = super::window::Window::current() {
            w.load_now();
        }
    });
    b
}

pub fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.set_tooltip_text(Some(tooltip));
    b.add_css_class("flat");
    b
}

/// A button with an icon before its label.
pub fn icon_text_button(icon: &str, text: &str, classes: &[&str]) -> gtk::Button {
    let b = gtk::Button::new();
    b.set_child(Some(&adw::ButtonContent::builder().icon_name(icon).label(text).build()));
    super::fit::button(&b);
    for c in classes {
        b.add_css_class(c);
    }
    b
}

/// The text of a menu's entry at large text: on two lines rather than wider than the window (such a menu loses its beginning or
/// doesn't open at all), and a word that is too long alone in smaller letters.
pub fn menu_text(l: &gtk::Label) {
    use gtk::prelude::*;
    let large = gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()).max(98304) as f64 / 98304.0;
    if large < 1.1 {
        return;
    }
    let room = (28.0 / large) as i32;
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::Word);
    l.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
    l.set_max_width_chars(room);
    let longest = l.text().split_whitespace().map(|w| w.chars().count() as i32).max().unwrap_or(0);
    if longest > room {
        // (An address or a name without spaces still breaks.)
        l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        let small = gtk::pango::AttrList::new();
        small.insert(gtk::pango::AttrFloat::new_scale(f64::max(room as f64 / longest as f64, 0.55)));
        l.set_attributes(Some(&small));
    }
}

/// An entry of a menu with an icon.
pub fn menu_entry(icon: &str, text: &str) -> gtk::Button {
    fn label(w: &gtk::Widget) -> Option<gtk::Label> {
        let mut c = w.first_child();
        while let Some(x) = c {
            if let Some(l) = x.downcast_ref::<gtk::Label>().cloned().or_else(|| label(&x)) {
                return Some(l);
            }
            c = x.next_sibling();
        }
        None
    }
    let b = icon_text_button(icon, text, &["flat"]);
    if let Some(c) = b.child().and_then(|c| c.first_child()) {
        c.set_halign(gtk::Align::Start);
    }
    if let Some(l) = label(b.upcast_ref()) {
        l.set_xalign(0.0);
        menu_text(&l);
    }
    b
}

/// The square button the Ctrl apps use for page actions.
pub fn square(icon: &str, tooltip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.set_tooltip_text(Some(tooltip));
    b.add_css_class("ctrl-square");
    b.set_valign(gtk::Align::Center); // (beside a title of two lines at large text it became a tall oval)
    b
}

pub fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let s = gtk::ScrolledWindow::new();
    s.set_hscrollbar_policy(gtk::PolicyType::Never);
    s.set_vexpand(true);
    s.set_child(Some(child));
    s
}

pub fn clamp(child: &impl IsA<gtk::Widget>) -> adw::Clamp {
    adw::Clamp::builder().maximum_size(760).tightening_threshold(600).child(child).build()
}

/// A page with Android's CtrlSubTopBar (square back button, the title on the left) and `child` under
/// it. Actions go on the returned bar's end (pack_end).
pub fn page(title: &str, child: &impl IsA<gtk::Widget>) -> (adw::NavigationPage, adw::HeaderBar) {
    let bar = BackBar::new(title);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&bar.hb);
    tv.set_content(Some(child));
    (adw::NavigationPage::builder().title(title).child(&tv).build(), bar.hb)
}

/// A page without a top bar's title or back button (first sign-in, loading).
pub fn bare_page(title: &str, child: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    let header = adw::HeaderBar::builder().show_title(false).show_back_button(false).css_classes(["ctrl-backbar"]).build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(child));
    adw::NavigationPage::builder().title(title).child(&tv).build()
}

/// A detail screen's top bar (CtrlSubTopBar): a 44 square back button with a thin edge, then the
/// title (titleMedium) on the left with an optional line under it, and actions on the right (pack_end).
#[derive(Clone)]
pub struct BackBar {
    pub hb: adw::HeaderBar,
    pub back: gtk::Button,
    pub title: gtk::Label,
    /// The column under the title, for a subtitle line (a label, or a dot and a label).
    pub sub: gtk::Box,
}

impl BackBar {
    /// Goes back a page (navigation.pop).
    pub fn new(title: &str) -> BackBar {
        let hb = adw::HeaderBar::builder().show_back_button(false).show_start_title_buttons(false).show_end_title_buttons(false).css_classes(["ctrl-backbar"]).build();
        hb.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
        let back = gtk::Button::builder().icon_name("go-previous-symbolic").tooltip_text(t("Back")).css_classes(["back-square"]).valign(gtk::Align::Center).build();
        back.set_action_name(Some("navigation.pop"));
        hb.pack_start(&back);
        let tl = gtk::Label::builder().label(title).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).natural_wrap_mode(gtk::NaturalWrapMode::None).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["back-title"]).build();
        let sub = vbox(0);
        sub.set_visible(false);
        let tb = vbox(1);
        tb.set_valign(gtk::Align::Center);
        tb.append(&tl);
        tb.append(&sub);
        hb.pack_start(&tb);
        BackBar { hb, back, title: tl, sub }
    }

    /// A mono line under the title; returns the label so it can change later.
    pub fn subtitle(&self, text: &str) -> gtk::Label {
        let l = line(text, &["back-sub"]);
        self.sub.append(&l);
        self.sub.set_visible(true);
        l
    }

    /// A custom line under the title (a status dot and a label).
    pub fn subtitle_widget(&self, w: &impl IsA<gtk::Widget>) {
        self.sub.append(w);
        self.sub.set_visible(true);
    }

    /// Closes a dialog instead of going back a page.
    pub fn closes(&self, d: &adw::Dialog) {
        self.back.set_action_name(None);
        self.back.set_icon_name("window-close-symbolic");
        self.back.set_tooltip_text(Some(t("Close")));
        let d = d.downgrade();
        self.back.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
    }
}

/// A sheet's top bar: the close button and an optional title, as in [BackBar].
pub fn sheet_bar(d: &adw::Dialog, title: &str) -> adw::HeaderBar {
    let title = if title.is_empty() { d.title().to_string() } else { title.to_string() };
    let b = BackBar::new(&title);
    b.title.set_visible(!title.is_empty());
    b.closes(d);
    b.hb
}

pub fn spinner() -> gtk::Widget {
    let s = adw::Spinner::new();
    s.set_size_request(40, 40);
    s.set_halign(gtk::Align::Center);
    s.set_valign(gtk::Align::Center);
    s.set_vexpand(true);
    s.set_margin_top(24);
    s.set_margin_bottom(24);
    s.upcast()
}

pub fn error_box(msg: &str, retry: Option<Rc<dyn Fn()>>) -> gtk::Widget {
    let b = vbox(12);
    b.set_valign(gtk::Align::Center);
    b.set_vexpand(true);
    b.set_margin_start(32);
    b.set_margin_end(32);
    b.set_margin_top(32);
    b.set_margin_bottom(32);
    let i = gtk::Image::from_icon_name("network-offline-symbolic");
    i.set_pixel_size(48);
    i.add_css_class("dim-label");
    b.append(&i);
    let l = gtk::Label::new(Some(msg));
    l.set_wrap(true);
    l.set_justify(gtk::Justification::Center);
    l.add_css_class("dim-label");
    b.append(&l);
    if let Some(r) = retry {
        let btn = button(t("Try again"), &["suggested-action", "pill"]);
        btn.set_halign(gtk::Align::Center);
        btn.connect_clicked(move |_| {
            crate::refused::start_anew();
            r();
        });
        b.append(&btn);
    }
    b.upcast()
}

/// Runs a server action; shows `done` (or the error) as a toast, then `on_ok`.
pub fn act<T, Fut>(done: Option<String>, fut: Fut, on_ok: impl FnOnce(T) + 'static)
where
    T: Send + 'static,
    Fut: Future<Output = anyhow::Result<T>> + Send + 'static,
{
    rt::spawn_local(async move {
        match rt::run(fut).await {
            Ok(v) => {
                on_ok(v);
                if let Some(d) = done {
                    toast(&d);
                }
            }
            Err(e) => toast(&err_text(&e)),
        }
    });
}

/// The buttons of a question show their whole text, on two lines when it's long in large text.
pub fn whole_buttons(w: &gtk::Widget) {
    if let Some(l) = w.downcast_ref::<gtk::Button>().and_then(|b| b.child()).and_downcast::<gtk::Label>() {
        l.set_ellipsize(gtk::pango::EllipsizeMode::None);
        l.set_wrap(true);
        l.set_justify(gtk::Justification::Center);
        // (The dialog counts with one line: the room for a second one is asked for when its width is known.)
        l.add_tick_callback(|l, _| {
            if l.width() == 0 {
                return gtk::glib::ControlFlow::Continue;
            }
            l.set_height_request(-1); // (what was asked for a longer text)
            l.set_height_request(l.measure(gtk::Orientation::Vertical, l.width()).1);
            gtk::glib::ControlFlow::Break
        });
        return;
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        whole_buttons(&ch);
        c = ch.next_sibling();
    }
}

/// A question with Cancel and one answer. `destructive` paints the answer red.
pub fn confirm(heading: &str, body: Option<&str>, answer: &str, destructive: bool, then: impl Fn() + 'static) -> adw::AlertDialog {
    let d = adw::AlertDialog::new(Some(heading), body);
    d.add_responses(&[("cancel", t("Cancel")), ("ok", answer)]);
    d.set_response_appearance("ok", if destructive { adw::ResponseAppearance::Destructive } else { adw::ResponseAppearance::Suggested });
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            then();
        }
    });
    if let Some(w) = Window::current() {
        d.present(Some(w.widget()));
    }
    d
}

/// [present], for a panel that may be higher than a phone on its side: it scrolls there.
pub fn present_low(d: &adw::Dialog) {
    if let Some(w) = Window::current() {
        crate::ui::panel::scrolls(d, w.widget());
    }
    present(d);
}

/// Shows a sheet; a message shows on it while it's open.
pub fn present(d: &impl IsA<adw::Dialog>) {
    if !d.is::<adw::AlertDialog>() {
        crate::ui::says::says(d.upcast_ref());
    }
    if let Some(w) = Window::current() {
        d.present(Some(w.widget()));
    }
}

/// Opens a web link (trailers, ratings, Radarr/Sonarr pages, play links): http and https only.
pub fn open_url(url: &str) {
    let u = url.trim();
    let ok = url::Url::parse(u).map(|p| (p.scheme() == "http" || p.scheme() == "https") && p.host_str().is_some()).unwrap_or(false);
    if !ok {
        return;
    }
    crate::ui::lock::expect_return();
    let parent = Window::current().map(|w| w.widget().clone().upcast::<gtk::Window>());
    gtk::UriLauncher::new(u).launch(parent.as_ref(), gtk::gio::Cancellable::NONE, |_| {});
}

pub fn clickable(w: &impl IsA<gtk::Widget>, f: impl Fn() + 'static) {
    let g = gtk::GestureClick::new();
    g.connect_released(move |g, _, _, _| {
        g.set_state(gtk::EventSequenceState::Claimed);
        f();
    });
    w.add_controller(g);
    w.set_cursor_from_name(Some("pointer"));
}

/// A horizontal row of something (posters, cards, logos) that scrolls sideways.
pub fn hrow(items: &[gtk::Widget], spacing: i32) -> gtk::ScrolledWindow {
    let b = hbox(spacing);
    b.set_margin_start(20);
    b.set_margin_end(20);
    for i in items {
        b.append(i);
    }
    let s = gtk::ScrolledWindow::new();
    s.set_vscrollbar_policy(gtk::PolicyType::Never);
    s.set_hscrollbar_policy(gtk::PolicyType::External);
    s.set_propagate_natural_height(true);
    s.set_child(Some(&b));
    s
}

/// Loads more when a scrolled list nears its end.
pub fn on_near_end(s: &gtk::ScrolledWindow, f: impl Fn() + 'static) {
    let f = Rc::new(f);
    let f2 = f.clone();
    s.vadjustment().connect_value_changed(move |a| {
        if a.value() + a.page_size() >= a.upper() - 600.0 {
            f2();
        }
    });
    s.connect_edge_reached(move |_, pos| {
        if pos == gtk::PositionType::Bottom {
            f();
        }
    });
}

/// A titled group of rows, as in the settings of every Ctrl app (SettingsKit.Group): the mono
/// upper-case label above, the rows in a 28 px block of the card tone.
pub fn group(title: Option<&str>) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::new();
    if let Some(t) = title {
        g.set_title(&glib::markup_escape_text(&t.to_uppercase()));
        wrap_title(g.upcast_ref());
    }
    g.add_css_class("ctrl-group");
    g
}

/// A row's icon in its small rounded tile (GroupRow: 36, corners 12, the raised tone).
pub fn row_tile(name: &str) -> gtk::Image {
    let i = gtk::Image::from_icon_name(name);
    i.add_css_class("row-tile");
    i.set_valign(gtk::Align::Center);
    i
}

/// A row that opens something: icon, title, subtitle, chevron.
pub fn nav_row(icon: Option<&str>, title: &str, subtitle: Option<&str>, f: impl Fn() + 'static) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(glib::markup_escape_text(title)).activatable(true).build();
    if let Some(s) = subtitle {
        r.set_subtitle(&glib::markup_escape_text(s));
    }
    if let Some(i) = icon {
        r.add_prefix(&row_tile(i));
    }
    r.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    r.connect_activated(move |_| f());
    r
}

/// A row that only shows something.
pub fn info_row(icon: Option<&str>, title: &str, subtitle: Option<&str>) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(glib::markup_escape_text(title)).build();
    if let Some(s) = subtitle {
        r.set_subtitle(&glib::markup_escape_text(s));
        r.set_subtitle_selectable(true);
    }
    if let Some(i) = icon {
        r.add_prefix(&row_tile(i));
    }
    r
}

pub fn switch_row(icon: Option<&str>, title: &str, subtitle: Option<&str>, on: bool, f: impl Fn(bool) + 'static) -> adw::SwitchRow {
    let r = adw::SwitchRow::builder().title(glib::markup_escape_text(title)).active(on).build();
    if let Some(s) = subtitle {
        r.set_subtitle(&glib::markup_escape_text(s));
    }
    if let Some(i) = icon {
        r.add_prefix(&row_tile(i));
    }
    r.connect_active_notify(move |r| {
        // A light tick when flipped, like the system switches (islandToggle).
        haptic(if r.is_active() { crate::haptic::ON } else { crate::haptic::OFF });
        f(r.is_active())
    });
    r
}

/// From 1.3 times on: too little room for a title and a value beside each other.
pub fn large_text() -> bool {
    gtk::Settings::default().is_some_and(|s| s.gtk_xft_dpi() as f64 > 1.29 * 98304.0)
}

/// The values of a choice row: over more lines when they are long, in the row and in its list.
fn wrap_values(r: &adw::ComboRow) {
    let text = |item: &gtk::ListItem| item.item().and_downcast::<gtk::StringObject>().map(|s| s.string()).unwrap_or_default();
    let value = gtk::SignalListItemFactory::new();
    value.connect_setup(|_, i| {
        let l = gtk::Label::builder().wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(1.0).justify(gtk::Justification::Right).max_width_chars(16).build();
        if let Some(i) = i.downcast_ref::<gtk::ListItem>() {
            i.set_child(Some(&l));
        }
    });
    value.connect_bind(move |_, i| {
        let Some(i) = i.downcast_ref::<gtk::ListItem>() else { return };
        if let Some(l) = i.child().and_downcast::<gtk::Label>() {
            l.set_label(&text(i));
        }
    });
    let list = gtk::SignalListItemFactory::new();
    list.connect_setup(|_, i| {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        b.append(&gtk::Label::builder().wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).hexpand(true).max_width_chars(if large_text() { 14 } else { 22 }).build());
        b.append(&gtk::Image::from_icon_name("object-select-symbolic"));
        if let Some(i) = i.downcast_ref::<gtk::ListItem>() {
            i.set_child(Some(&b));
            i.connect_selected_notify(|i| {
                if let Some(c) = i.child().and_then(|b| b.last_child()) {
                    c.set_opacity(if i.is_selected() { 1.0 } else { 0.0 });
                }
            });
        }
    });
    list.connect_bind(move |_, i| {
        let Some(i) = i.downcast_ref::<gtk::ListItem>() else { return };
        let Some(b) = i.child() else { return };
        if let Some(l) = b.first_child().and_downcast::<gtk::Label>() {
            l.set_label(&text(i));
        }
        if let Some(c) = b.last_child() {
            c.set_opacity(if i.is_selected() { 1.0 } else { 0.0 });
        }
    });
    r.set_factory(Some(&value));
    r.set_list_factory(Some(&list));
}

/// A row showing the current choice; picking another calls `f` with its position.
pub fn choice_row(icon: Option<&str>, title: &str, options: &[&str], selected: u32, f: impl Fn(u32) + 'static) -> adw::ComboRow {
    let r = adw::ComboRow::builder().title(title).use_markup(false).model(&gtk::StringList::new(options)).selected(selected).build();
    wrap_values(&r);
    // Large text: the value goes under the title. Beside it, its second line was cut through the middle.
    if large_text() {
        r.set_factory(Some(&gtk::SignalListItemFactory::new()));
        let show = |r: &adw::ComboRow| r.set_subtitle(&r.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string().to_string()).unwrap_or_default());
        show(&r);
        r.connect_selected_item_notify(show);
    }
    if let Some(i) = icon {
        r.add_prefix(&row_tile(i));
    }
    r.connect_selected_notify(move |r| f(r.selected()));
    r
}

/// A labelled dropdown in a column (dialogs and sheets).
pub fn labelled(title: &str, w: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = vbox(4);
    b.append(&label(title, &["caption-heading", "dim-label"]));
    b.append(w);
    b
}

/// A filter chip (a toggle button with the chip look).
pub fn chip(text: &str, active: bool) -> gtk::ToggleButton {
    let c = gtk::ToggleButton::with_label(text);
    c.add_css_class("ctrl-chip");
    c.set_active(active);
    c
}

/// A row of chips that scrolls sideways.
pub fn chip_row(chips: &[gtk::Widget]) -> gtk::ScrolledWindow {
    let s = hrow(chips, 8);
    s.set_margin_top(4);
    s.set_margin_bottom(4);
    s
}

/// Chips where exactly one is on: `f` gets the key picked.
pub fn radio_chips(options: &[(&str, &str)], selected: &str, f: impl Fn(String) + 'static) -> Vec<gtk::Widget> {
    let f = Rc::new(f);
    let mut group: Option<gtk::ToggleButton> = None;
    let mut out = vec![];
    for (k, l) in options {
        let c = chip(l, *k == selected);
        if let Some(g) = &group {
            c.set_group(Some(g));
        } else {
            group = Some(c.clone());
        }
        let (k, f) = (k.to_string(), f.clone());
        c.connect_toggled(move |c| {
            if c.is_active() {
                f(k.clone());
            }
        });
        out.push(c.upcast());
    }
    out
}

/// Copies text without it lingering in clipboard previews longer than needed.
pub fn copy(text: &str) {
    if let Some(d) = gtk::gdk::Display::default() {
        d.clipboard().set_text(text);
        toast(t("Copied"));
    }
}

/// The mono, upper-case label of the Ctrl apps (section titles, small status lines).
pub fn section_label(text: &str) -> gtk::Label {
    lines(&text.to_uppercase(), &["ctrl-label"])
}

/// A Ctrl card (22 px corners, surface colour, hairline border).
pub fn card(spacing: i32) -> gtk::Box {
    let b = vbox(spacing);
    b.add_css_class("ctrl-card");
    b
}

/// The square dot the Ctrl apps put before a status word.
pub fn dot(class: &str) -> gtk::Box {
    let d = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    d.add_css_class("ctrl-dot");
    d.add_css_class(class);
    d.set_valign(gtk::Align::Center);
    d
}

/// A mono chip drawn over video: light text on a dark scrim, with an optional square dot.
pub fn overlay_chip(text: &str, dot_class: Option<&str>, pulse: bool) -> gtk::Box {
    let b = hbox(7);
    b.add_css_class("video-chip");
    if let Some(c) = dot_class {
        let d = dot(c);
        if pulse {
            d.add_css_class("pulse");
        }
        b.append(&d);
    }
    let l = gtk::Label::new(Some(text));
    b.append(&l);
    b.set_halign(gtk::Align::Start);
    b.set_valign(gtk::Align::Start);
    b
}

/// A chip whose text may be a sentence with a button beside it; tighter on a window of 360 px.
pub fn sentence_chip(chip: &gtk::Box) {
    chip.add_css_class("sentence");
    chip.set_margin_end(8);
    crate::ui::fit::when_sized(chip, |c, width| {
        if width < 380 { c.add_css_class("narrow") } else { c.remove_css_class("narrow") }
    });
}

/// "Try again" in a chip over video.
pub fn again_button() -> gtk::Button {
    let b = gtk::Button::with_label(t("Try again"));
    b.set_css_classes(&["flat", "again"]);
    b.set_valign(gtk::Align::Center);
    b
}

/// A square control drawn over video (dark scrim, light icon).
pub fn video_button(icon: &str, tooltip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.set_tooltip_text(Some(tooltip));
    b.add_css_class("video-button");
    b
}

/// The wordmark of the Ctrl apps: "FrigateCtrl", small and muted.
pub fn wordmark() -> gtk::Label {
    let l = gtk::Label::new(Some("FrigateCtrl"));
    l.add_css_class("wordmark");
    l
}

/// The hero (CtrlHeroCard): no box, a semibold mono label row in the text colour over a big number.
pub fn hero(label: &str, trailing: &str, content: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = vbox(14);
    b.add_css_class("hero-card");
    b.append(&name_and_value(&lines(label, &["ctrl-label", "strong"]), &lines(trailing, &["ctrl-label", "strong"]), 40));
    b.append(content);
    b
}

/// A thin progress bar: the fraction, or empty while it isn't known yet (never moving by itself).
pub fn progress(fraction: Option<f64>) -> gtk::ProgressBar {
    let p = gtk::ProgressBar::new();
    p.add_css_class("ctrl-progress");
    p.set_fraction(fraction.unwrap_or(0.0).clamp(0.0, 1.0));
    p
}

/// Hands a downloaded file to another app ("Share"): the app chooser opens.
pub fn share_file(path: &std::path::Path) {
    crate::ui::lock::expect_return();
    let parent = Window::current().map(|w| w.widget().clone().upcast::<gtk::Window>());
    let l = gtk::FileLauncher::new(Some(&gtk::gio::File::for_path(path)));
    l.set_always_ask(true);
    l.launch(parent.as_ref(), gtk::gio::Cancellable::NONE, |r| {
        if let Err(e) = r {
            if !e.matches(gtk::DialogError::Dismissed) && !e.matches(gtk::DialogError::Cancelled) {
                toast(&e.to_string());
            }
        }
    });
}

/// A text entry dialog: `then(text)` on the answer.
pub fn ask_text(heading: &str, body: Option<&str>, label: &str, initial: &str, placeholder: Option<&str>, answer: &str, then: impl Fn(String) + 'static) {
    let d = adw::AlertDialog::new(Some(heading), body);
    let e = gtk::Entry::new();
    e.set_text(initial);
    e.set_max_length(100);
    e.set_placeholder_text(placeholder.or(Some(label)));
    e.set_activates_default(true);
    d.set_extra_child(Some(&labelled(label, &e)));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", answer)]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    let e2 = e.clone();
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            then(e2.text().to_string());
        }
    });
    present(&d);
}

const DAYS: [[&str; 7]; 4] = [
    ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"],
    ["maandag", "dinsdag", "woensdag", "donderdag", "vrijdag", "zaterdag", "zondag"],
    ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"],
    ["Montag", "Dienstag", "Mittwoch", "Donnerstag", "Freitag", "Samstag", "Sonntag"],
];
const DAYS_SHORT: [[&str; 7]; 4] = [
    ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
    ["ma", "di", "wo", "do", "vr", "za", "zo"],
    ["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."],
    ["Mo.", "Di.", "Mi.", "Do.", "Fr.", "Sa.", "So."],
];
const MONTHS: [[&str; 12]; 4] = [
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"],
    ["januari", "februari", "maart", "april", "mei", "juni", "juli", "augustus", "september", "oktober", "november", "december"],
    ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"],
    ["Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember"],
];
const MONTHS_SHORT: [[&str; 12]; 4] = [
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
    ["jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec"],
    ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."],
    ["Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.", "Dez."],
];

/// Seconds since 1970 as local date and time in a strftime pattern, with day and month names in
/// the app's language (the phone's C library may not have them).
pub fn fmt_time(t0: f64, pattern: &str) -> String {
    let Ok(d) = glib::DateTime::from_unix_local(t0.floor() as i64) else { return String::new() };
    let l = match crate::i18n::lang() {
        "nl" => 1,
        "fr" => 2,
        "de" => 3,
        _ => 0,
    };
    let wd = (d.day_of_week() - 1).clamp(0, 6) as usize;
    let mo = (d.month() - 1).clamp(0, 11) as usize;
    let p = pattern.replace("%A", DAYS[l][wd]).replace("%a", DAYS_SHORT[l][wd]).replace("%B", MONTHS[l][mo]).replace("%b", MONTHS_SHORT[l][mo]);
    d.format(&p).map(|s| s.to_string()).unwrap_or_default()
}

pub fn now_f() -> f64 {
    glib::real_time() as f64 / 1e6
}

/// One decimal, in the phone's own way of writing numbers.
pub fn fmt1(v: f64) -> String {
    let s = format!("{v:.1}");
    if matches!(crate::i18n::lang(), "nl" | "fr" | "de") { s.replace('.', ",") } else { s }
}

/// A short haptic tick through feedbackd (the phone's vibration motor), without sound.
pub fn haptic_tick() {
    haptic(crate::haptic::TOUCH);
}

/// A feedbackd event (button-pressed, button-released), vibration only.
pub fn haptic(event: &'static str) {
    crate::haptic::haptic(crate::app_id(), event);
}

/// The camera's live and snapshot area: 16:9, rounded, black behind the picture.
pub fn video_frame(child: &impl IsA<gtk::Widget>) -> crate::ui::ratio::RatioBox {
    let f = crate::ui::ratio::RatioBox::new(16.0 / 9.0, child);
    f.add_css_class("video-frame");
    f
}

/// Keeps `value` alive as long as `w` exists (players and live views that only hold their widgets weakly).
pub fn keep_alive<T: 'static>(w: &impl IsA<gtk::Widget>, value: T) {
    let cell = std::cell::RefCell::new(Some(value));
    w.connect_destroy(move |_| {
        cell.borrow_mut().take();
    });
}

/// Calls `f(true)` when `w` comes on screen and `f(false)` when it leaves it. "On screen" is mapped
/// and the window not suspended: on a phone a window behind another app or on a locked phone stays
/// mapped, so refresh timers that only look at "mapped" keep running there for nobody.
pub fn on_screen(w: &impl IsA<gtk::Widget>, f: impl Fn(bool) + 'static) {
    let w = w.upcast_ref::<gtk::Widget>();
    let f = Rc::new(f);
    let state = Rc::new(std::cell::Cell::new(false));
    let update: Rc<dyn Fn(&gtk::Widget)> = {
        let (f, state) = (f.clone(), state.clone());
        Rc::new(move |w: &gtk::Widget| {
            let on = w.is_mapped() && !w.root().and_downcast::<gtk::Window>().is_some_and(|x| x.is_suspended());
            if state.replace(on) != on {
                f(on);
            }
        })
    };
    // The window is known once the widget is in it: listen for its suspension from the first map on.
    let hooked = Rc::new(std::cell::Cell::new(false));
    let mapped: Rc<dyn Fn(&gtk::Widget)> = {
        let u = update.clone();
        Rc::new(move |w: &gtk::Widget| {
            if !hooked.replace(true) {
                if let Some(win) = w.root().and_downcast::<gtk::Window>() {
                    let (u, weak) = (u.clone(), w.downgrade());
                    let id = win.connect_suspended_notify(move |_| {
                        if let Some(w) = weak.upgrade() {
                            u(&w);
                        }
                    });
                    let (ww, id) = (win.downgrade(), std::cell::RefCell::new(Some(id)));
                    w.connect_destroy(move |_| {
                        if let (Some(win), Some(id)) = (ww.upgrade(), id.take()) {
                            win.disconnect(id);
                        }
                    });
                }
            }
            u(w);
        })
    };
    let m = mapped.clone();
    w.connect_map(move |w| m(w));
    let u = update.clone();
    w.connect_unmap(move |w| u(w));
    if w.is_mapped() {
        mapped(w);
    }
}

/// Before a part is built again: without this GTK gives the focus of a tapped button that goes to the first button of
/// the page, and the page jumps there.
pub fn let_go(part: &impl IsA<gtk::Widget>) {
    if let Some(root) = part.root().filter(|r| r.focus().is_some_and(|w| w.is_ancestor(part))) {
        root.set_focus(None::<&gtk::Widget>);
    }
}

/// A long heading goes over two lines (GTK's own cuts it off with "…").
fn wrap_title(w: &gtk::Widget) {
    let mut c = w.first_child();
    while let Some(ch) = c {
        match ch.downcast_ref::<gtk::Label>() {
            Some(l) if l.has_css_class("heading") => {
                l.set_ellipsize(gtk::pango::EllipsizeMode::None);
                l.set_wrap(true);
                l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            }
            Some(_) => {}
            None => wrap_title(&ch),
        }
        c = ch.next_sibling();
    }
}

/// Smaller letters when the widest word of `l` is wider than `room`.
pub fn word_fits(l: &gtk::Label, room: i32) {
    l.set_attributes(None);
    l.set_wrap_mode(gtk::pango::WrapMode::Word);
    let mut scale = 1.0;
    for _ in 0..3 {
        let word = l.measure(gtk::Orientation::Horizontal, -1).0;
        if word <= room || room <= 0 {
            break;
        }
        scale = f64::max(scale * room as f64 / word as f64 * 0.98, 0.65);
        let small = gtk::pango::AttrList::new();
        small.insert(gtk::pango::AttrFloat::new_scale(scale));
        l.set_attributes(Some(&small));
    }
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
}

/// The name in the tab bar's pill: smaller letters when the bar, with the icons beside it, would be wider than the window.
pub fn tab_fits(bar: &gtk::Box, name: &gtk::Label) {
    let bar = bar.downgrade();
    crate::ui::fit::when_sized(name, move |l, width| {
        let Some(bar) = bar.upgrade() else { return };
        l.set_attributes(None);
        l.set_ellipsize(gtk::pango::EllipsizeMode::None);
        let wide = |w: &gtk::Widget| w.measure(gtk::Orientation::Horizontal, -1).0;
        word_fits(l, width - 16 - (wide(bar.upcast_ref()) - wide(l.upcast_ref())));
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    });
}
