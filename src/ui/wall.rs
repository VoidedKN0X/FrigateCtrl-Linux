// SPDX-License-Identifier: GPL-3.0-only
//! The live wall (WallScreen.kt): every camera (of a group, if one is chosen) playing live side by
//! side without sound, or Frigate's own Birdseye picture played like one camera. Tap a camera to open
//! it. A phone decodes only a few videos at once, so the cameras after the first six show a snapshot
//! every second instead.

use adw::prelude::*;

use crate::api::frigate;
use crate::i18n::{f, t};
use crate::media::live::Live;
use crate::rt;
use crate::ui::window::Window;
use crate::ui::{img, util};

const WALL_LIVE_MAX: usize = 6;

pub fn page(win: &Window, birdseye: bool, group: Option<String>) -> adw::NavigationPage {
    let header = adw::HeaderBar::new();
    let tbox = util::vbox(2);
    tbox.append(&util::line(if birdseye { t("Birdseye") } else { t("Live wall") }, &["heading"]));
    tbox.append(&util::line(&t("LIVE").to_uppercase(), &["ctrl-label"]));
    header.set_title_widget(Some(&tbox));
    let body = util::vbox(10);
    util::margins(&body, 4, 16, 16);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&util::scroll(&body)));
    let page = adw::NavigationPage::builder().title(if birdseye { t("Birdseye") } else { t("Live wall") }).child(&tv).build();
    win.keep_awake_while_shown(&body);
    if birdseye {
        // Birdseye is one go2rtc stream named "birdseye" (only when it's restreamed).
        let live = Live::new("birdseye", "birdseye", true, true);
        body.append(&util::video_frame(live.widget()));
        util::keep_alive(&page, live);
        return page;
    }
    body.append(&util::spinner());
    let w = win.clone();
    let holder = page.downgrade();
    rt::spawn_local(async move {
        let r = rt::run(frigate::cameras()).await;
        while let Some(c) = body.first_child() {
            body.remove(&c);
        }
        let list = match r {
            Ok(all) => {
                let in_group = group.as_ref().and_then(|g| frigate::groups().into_iter().find(|x| &x.name == g)).map(|g| g.cameras);
                all.into_iter().filter(|c| c.enabled && in_group.as_ref().map(|l| l.contains(&c.name)).unwrap_or(true)).collect::<Vec<_>>()
            }
            Err(e) => {
                body.append(&util::label(&util::err_text(&e), &["dim-label"]));
                return;
            }
        };
        if list.is_empty() {
            body.append(&util::label(t("Nothing matches this view."), &["dim-label"]));
            return;
        }
        let grid = gtk::FlowBox::new();
        grid.set_selection_mode(gtk::SelectionMode::None);
        grid.set_homogeneous(true);
        grid.set_column_spacing(10);
        grid.set_row_spacing(10);
        grid.set_min_children_per_line(1);
        grid.set_max_children_per_line(4);
        for (i, cam) in list.iter().enumerate() {
            let ov = gtk::Overlay::new();
            if i < WALL_LIVE_MAX {
                let live = Live::new(&cam.name, &cam.wall_stream(), true, false);
                ov.set_child(Some(live.widget()));
                if let Some(pg) = holder.upgrade() {
                    util::keep_alive(&pg, live);
                }
            } else {
                let pic = img::picture(false);
                img::refreshing(&pic, frigate::latest_jpg(&cam.name, 360), 1000, None);
                ov.set_child(Some(&pic));
            }
            let bar = util::hbox(8);
            bar.add_css_class("name-scrim");
            bar.add_css_class("compact");
            bar.set_valign(gtk::Align::End);
            bar.append(&util::dot("accent-dot"));
            let nl = util::line(&cam.display_name().to_uppercase(), &["camera-name"]);
            nl.set_hexpand(true);
            bar.append(&nl);
            bar.set_can_target(false);
            ov.add_overlay(&bar);
            let fr = util::video_frame(&ov);
            fr.set_size_request(280, -1);
            let (w2, n) = (w.clone(), cam.name.clone());
            util::clickable(&fr, move || w2.open_route(&format!("camera:{n}")));
            grid.append(&fr);
        }
        body.append(&grid);
        if list.len() > WALL_LIVE_MAX {
            body.append(&util::label(&f("The first {a0} cameras play live video. The others show a snapshot every second, because a phone can only decode a few videos at once.", &[("a0", &WALL_LIVE_MAX as &dyn std::fmt::Display)]), &["caption", "dim-label"]));
        }
    });
    page
}
