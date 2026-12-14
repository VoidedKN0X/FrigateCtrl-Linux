# FrigateCtrl for Linux phones

**Watch and review your Frigate cameras from your phone.**

A native GTK4/libadwaita version of [FrigateCtrl](https://github.com/VoidedKN0X/FrigateCtrl), the app
for [Frigate NVR](https://frigate.video), for Linux phones (postmarketOS/Alpine, Phosh). Written in
Rust against Frigate's HTTP API, with video through GStreamer and the Ctrl series look of the Android
app. No Android runtime, no emulation, no web view.

Part of the Ctrl series by VKNXWorks.

## Install on your phone (postmarketOS / Alpine, aarch64)

Download `FrigateCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/FrigateCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita gnome-keyring gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav gst-plugins-rs-gtk4 libwebp
tar xzf FrigateCtrl-Linux-*-aarch64-alpine.tar.gz && cd FrigateCtrl-Linux-*-aarch64-alpine
sh install.sh
```

On a standard postmarketOS Phosh install all of these are already there.

## Features

Everything FrigateCtrl for Android does, on a Linux phone:

- **Camera grid** with live snapshots (refreshing every 2, 4 or 10 s, or not), camera-group filters,
  a badge with each camera's new alerts and the unreviewed alerts of the last 24 hours in the hero
  card; 1, 2 or 3 columns or automatic; disabled cameras shown or hidden; pull down to refresh
- **Live view** about one second behind: go2rtc's fragmented MP4 from Frigate's `/live/mse`
  websocket, decoded by GStreamer (hardware decoding where the phone has it), with sound, pinch to
  zoom up to 8× (double-tap to zoom on a spot), fullscreen and a landscape layout, the stream picker
  (main or sub stream, "Prefer sub stream"), a snapshot until the first frame shows, automatic
  reconnects when the picture freezes, and refreshing snapshots with the reason when video can't play
- **Live wall** of all your cameras (or a group) side by side, the first six live and the others as
  snapshots, and **Birdseye** when Frigate restreams it
- **Explore**: every tracked object with its thumbnail, filtered by camera, object and time (24 hours,
  7 or 30 days, all time), with older ones page by page, searched by description when your server
  has semantic search on, and its snapshot, sub label, confidence, zones and description, with the
  way into History at that moment
- **Two-way talk** on cameras with a speaker: the microphone goes to the camera through go2rtc's
  WebRTC backchannel (Opus or G.711, whichever the camera takes), directly or through the STUN and
  TURN (UDP) servers in your go2rtc config
- **PTZ controls**: joystick, hold-to-zoom, focus and presets (cameras with an `onvif:` section)
- **Camera switches**: camera on/off, detection, recording, snapshots, audio detection and Frigate's
  notifications, live through Frigate's websocket
- **History** through Frigate's recordings in one-hour windows: a precise timeline you can drag,
  pinch to zoom, tap and fling, showing recordings, motion, alerts and detections, with haptic ticks
  on its marks; scrub pictures from Frigate's preview clips that follow your finger; play, pause,
  steps of 0.1 to 30 s, previous and next event, 0.5× to 16×; a date picker
- **Events list**: swipe right (or use the menu) to mark reviewed or unreviewed, mark all, filter by
  unreviewed or alerts, and save, share or export any event
- **Save or share clips** of any event or chosen range (up to an hour), saved in Videos/FrigateCtrl
- **Server exports**: export a range on your Frigate server (real time or 25× time-lapse), follow its
  progress right in History (with a percentage on Frigate 0.18 and newer) and save it when it's
  ready; play, save, share, rename or delete exports from the Exports tab
- **Frigate 0.18**: switch the server's profile, and run a motion search over part of a camera's
  picture (both only shown on 0.18 or newer)
- **System health**: detection fps, uptime and available updates, CPU, GPU, memory, detector speed and
  temperature, disk usage per volume and per camera, and each camera's fps
- **Alert notifications** with the snapshot, camera, objects and time; tap one to open that moment
  in History. A background check every 15 minutes or more, and optional instant push through your
  own ntfy server
- **Notification buttons**: mark an alert reviewed or snooze its camera for an hour
- **Notification filters**: per camera and per object, alerts only or alerts and detections, quiet
  hours, snoozed cameras, and a test notification
- **App lock** with its own PIN and optional fingerprint unlock (fprintd); your login stays encrypted
  while the app is locked, and "Alerts while locked" chooses between the two
- **Self-signed certificates** are pinned: you confirm the fingerprint once, and only that
  certificate is accepted after that. Plain http only after a clear warning
- **Back up and restore settings** to a file that never holds the server address, a login or the PIN
  (the same file format as the Android app)
- **Ctrl Tonal look**, as in FrigateCtrl 3.19 for Android: every screen built from deep tones of one
  colour family (soft light ones in light mode), cards and settings lists as solid rounded blocks one
  tone above the background with icons in small tiles, the floating pill tab bar (see-through in the
  bar tone; the selected tab on a soft accent pill with its name; the tabs move into the header on wide
  screens) and Android's back bars on detail screens. Light and dark follow Phosh's dark-style setting
  or your choice (System, Light, Dark, Black). **Colour from wallpaper** (on by default) takes the tones
  from the phone's accent colour, otherwise from FrigateCtrl's pink; **Reduce transparency** makes the
  tab bar solid. Switches tick through feedbackd. The system fonts only (the phone's monospace font for
  numbers, times and labels)
- **A hidden easter egg** in Explore
- **English, Dutch, French and German**, following your phone's language

## Getting started

1. Enter your Frigate address, e.g. `https://192.168.1.20:8971` or `https://frigate.example.com`.
2. Enter your Frigate username and password. Leave the username empty if your Frigate has no login (port 5000).
3. If Frigate uses its built-in self-signed certificate, turn on **Allow self-signed certificate**.
4. Tap **Connect**. With a self-signed certificate, check that the SHA-256 fingerprint shown matches
   your server's and tap **Trust**. With a plain `http://` address the app warns you first; tap
   **Connect anyway** only on your own network.

Settings, the server and login, log out and About are behind your profile picture at the top right.

## Notifications

Turn them on under **Settings › Notifications**. FrigateCtrl then starts hidden when you log in to
the phone (an autostart entry, like Android's background job) and asks your Frigate server for new
alerts (and detections, if you choose) every 15, 30 or 60 minutes or less often. Closing the window
keeps it checking; only alerts from the moment you turned notifications on are notified.

**Instant alerts with ntfy (optional).** Turn on **Instant alerts with ntfy** and copy the **push
address** (a random topic on the ntfy server you choose, ntfy.sh by default). FrigateCtrl keeps one
connection open to it. Frigate can't send to ntfy itself, so forward its `frigate/reviews` MQTT
messages there, for example with a Home Assistant automation:

```yaml
rest_command:
  frigatectrl_push:
    url: "https://ntfy.example.com/frigatectrlXXXXXXXX"   # your push address
    method: POST
    payload: "{{ review_id }}"

automation:
  - alias: FrigateCtrl push
    triggers:
      - trigger: mqtt
        topic: frigate/reviews
    conditions:
      - condition: template
        value_template: "{{ trigger.payload_json.type == 'new' }}"
    actions:
      - action: rest_command.frigatectrl_push
        data:
          review_id: "{{ trigger.payload_json.after.id }}"
```

Any MQTT-to-HTTP bridge works too, e.g. `mosquitto_sub -t frigate/reviews | while read -r m; do curl -s -d "$m" "<push address>"; done`.
A push only wakes FrigateCtrl up: it then asks your Frigate server what's new, so the alert, picture
and filters are always your server's. The body can be empty, a review id or Frigate's whole message.

With the app lock on, alerts wait until you unlock FrigateCtrl, because your login is encrypted with
your PIN. Turn on **Alerts while locked** to keep it encrypted with the phone's keyring only; those
alerts then show without the camera picture while the app is locked.

## Privacy

FrigateCtrl has no analytics, crash reporting or tracking. It only talks to your own Frigate server,
the ntfy server you choose (only with instant alerts on), and for two-way talk only the STUN and TURN
servers listed under `go2rtc: webrtc: ice_servers:` in your Frigate config. Your password and login token are
kept in the phone's keyring. Camera pictures are kept in memory only, never on disk, and video goes
from Frigate to GStreamer through a small server inside the app on 127.0.0.1 (with a random secret in
every address), so the login and the pinned certificate apply to video too.

## Build

```sh
scripts/make-sysroot.sh                          # once: the phone's libraries (Alpine aarch64)
scripts/build-phone.sh --release                 # cross-build for the phone
PHONE=user@172.16.42.1 scripts/install-phone.sh  # build and install into the phone's ~/.local
scripts/make-release.sh                          # the release tarball
cargo run                                        # run on this computer for testing
```

Translations come from the Android app's strings:
`python3 -I scripts/i18n.py table . <FrigateCtrl>/app/src/main/res` (with `data/i18n/manual-*.json`
for the few strings only this version has).

For checking screens on a device: `FRIGATECTRL_TEST=1` (a test instance with its own app id and
keyring items, so it never touches a running FrigateCtrl or its secrets; use it with temporary
`XDG_CONFIG_HOME`/`XDG_DATA_HOME`/`XDG_CACHE_HOME`), `FRIGATECTRL_TAB=explore|exports|health`,
`FRIGATECTRL_PAGE=you|settings|notifications|camera:<name>|history:<name>|wall:|birdseye|motion:<name>`,
and `FRIGATECTRL_LOG=frigatectrl=debug`.

## Licence

GPL-3.0-only, like FrigateCtrl. © VKNXWorks. FrigateCtrl is an independent app and isn't made by or
affiliated with the Frigate project. Some icons are from Google's Material Symbols (Apache-2.0).

Not possible on Phosh, so not in this version: picture-in-picture (Phosh has no floating windows),
**Hide in screenshots** and **Hide in recent apps** (Phosh offers apps no way to do either; the
setting is kept in settings backups for the Android app), hiding other apps' floating windows over the
lock screen, requiring the phone to be unlocked before a notification's buttons act (Phosh doesn't
offer that to apps; Snooze still needs FrigateCtrl unlocked when its lock is on), big pictures in
notifications (Phosh shows the snapshot as the notification's icon), Android's notification
permission and battery settings (Linux has neither; "Sound and importance" opens the phone's
notification settings), a share sheet (Share opens the app chooser for the clip instead), and
relaying two-way talk through a TURN server (only direct and STUN connections are used). **Colour from
wallpaper**: Phosh offers apps no wallpaper colours (Material You), so FrigateCtrl works its tones out
from the accent colour chosen in the phone's settings (libadwaita's system accent) the same way Android
does from its own colour. **The tab bar's blur**: GTK can't blur what scrolls under a widget, so the bar
is see-through in its tone without the blur. **The app icon** is the Android one on its dark tile: a
desktop icon can't switch between the light and dark tile with the theme, and Phosh has no themed
(monochrome) icons. **The Theme choice** (System, Light, Dark, Black) stays in Settings: Android
follows the phone, and on Phosh some apps need their own choice.
