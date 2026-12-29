# FrigateCtrl for Linux phones

[![Tests](https://github.com/VoidedKN0X/FrigateCtrl-Linux/actions/workflows/ci.yml/badge.svg?branch=main&event=push)](https://github.com/VoidedKN0X/FrigateCtrl-Linux/actions/workflows/ci.yml) [![Latest release](https://img.shields.io/github/v/release/VoidedKN0X/FrigateCtrl-Linux?label=release)](https://github.com/VoidedKN0X/FrigateCtrl-Linux/releases/latest) [![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)

**Watch and review your Frigate cameras from your phone.**

A native GTK4/libadwaita version of [FrigateCtrl](https://github.com/VoidedKN0X/FrigateCtrl), the app
for [Frigate NVR](https://frigate.video), for Linux phones (postmarketOS/Alpine, Phosh). Written in
Rust against Frigate's HTTP API, with video through GStreamer and the Ctrl series look of the Android
app. No Android runtime, no emulation, no web view.

Part of the Ctrl series by VKNXWorks.

## Screenshots

<p>
  <img src="data/screenshots/1-cameras.png" width="200" alt="Cameras with live pictures and new alerts">
  <img src="data/screenshots/2-explore.png" width="200" alt="Explore tracked objects by time, camera and kind">
  <img src="data/screenshots/3-settings.png" width="200" alt="Settings">
</p>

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
- **Faces and number plates**: filter Explore by a recognised name or plate, and with face recognition on
  your server a **Faces** page: the people it knows with their pictures, rename or delete them, and say who
  is on the faces it saw lately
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
- **Ctrl Tonal look**, as in FrigateCtrl for Android: every screen built from deep tones of one
  colour family (soft light ones in light mode), cards and settings lists as solid rounded blocks one
  tone above the background with icons in small tiles, the floating pill tab bar (see-through in the
  bar tone; the selected tab on a soft accent pill with its name; the tabs move into the header on wide
  screens) and Android's back bars on detail screens. Light and dark follow Phosh's dark-style setting
  or your choice (System, Light, Dark, Black). **Colour from wallpaper** (on by default) takes the tones
  from the phone's accent colour, otherwise from FrigateCtrl's pink; **Reduce transparency** makes the
  tab bar solid. The system fonts only (the phone's monospace font for
  numbers, times and labels)
- **Short vibrations** when you switch tabs, flip a switch, steer a camera or type your PIN; a firmer
  one after a wrong PIN. They follow the phone's own feedback setting (feedbackd): on silent nothing
  vibrates. The ticks while you scrub through History have a switch of their own (**Haptic ticks**).
- **A hidden easter egg** in Explore
- **English, Dutch, French and German**, following your phone's language

## Install on your phone (postmarketOS / Alpine, aarch64)

**With apk (recommended).** Add the [Ctrl apk repository](https://github.com/VoidedKN0X/ctrl-apk) to the phone once (three commands, in its README), then:

```sh
sudo apk add frigatectrl
```

It installs in `/usr` with everything it needs, and updates with the rest of the system (`sudo apk upgrade`, or GNOME Software's updates).

**Or by hand, from a release:**

Download `FrigateCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/FrigateCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita gnome-keyring gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav gst-plugins-rs-gtk4 libwebp
tar xzf FrigateCtrl-Linux-*-aarch64-alpine.tar.gz && cd FrigateCtrl-Linux-*-aarch64-alpine
sh install.sh
```

On a standard postmarketOS Phosh install all of these are already there.

## Built by GitHub

**Built by GitHub, not on a personal computer.** Releases are built by [GitHub Actions](.github/workflows/ci.yml)
from the code in this repository, natively on aarch64 in Alpine edge, after the tests pass; the job that
builds has no secrets and the job that publishes runs none of the app's code.

**Check a download.** Compare `sha256sum FrigateCtrl-Linux-<version>-aarch64-alpine.tar.gz` with the SHA-256 in
the release notes, and check where it was built with the [GitHub CLI](https://cli.github.com/):
`gh attestation verify FrigateCtrl-Linux-<version>-aarch64-alpine.tar.gz -R VoidedKN0X/FrigateCtrl-Linux --signer-workflow VoidedKN0X/ctrl-apk/.github/workflows/app-release.yml`
(the release workflow is shared by all Ctrl apps and lives in the Ctrl apk repository).

## Getting started

1. Enter your Frigate address, e.g. `https://192.168.0.20:8971` or `https://frigate.example.com`.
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
keeps it checking; only alerts from the moment you turned notifications on are notified. Turn
**Run in the background** off and FrigateCtrl ends with its window and doesn't start at login (alerts only while it's open).
With [NtfyCtrl](https://github.com/VoidedKN0X/NtfyCtrl-Linux) installed and switched on, FrigateCtrl doesn't keep running for the checks: NtfyCtrl's small service wakes it for each push or check.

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

## Security

Found a security problem? Please don't open a public issue: [report it privately](https://github.com/VoidedKN0X/FrigateCtrl-Linux/security/advisories/new). [SECURITY.md](SECURITY.md) says what counts, which versions get fixes and how releases are built and protected.

## Development

Building from source and testing: [DEVELOPMENT.md](DEVELOPMENT.md).

## Support the project

FrigateCtrl is free and open source. If it's useful to you, you can support development on [GitHub Sponsors](https://github.com/sponsors/VoidedKN0X). Bugs and ideas are welcome in the [issue tracker](https://github.com/VoidedKN0X/FrigateCtrl-Linux/issues). Starring the repo helps too.

## The Ctrl series

Native apps for self-hosted services and everyday tools, all with the same design. Most of them exist for Android and for Linux phones (postmarketOS / Phosh). The Android apps install from their Releases page or the [CtrlF-Droid](https://github.com/VoidedKN0X/CtrlF-Droid) F-Droid repo, the Linux apps with apk from the [Ctrl apk repository](https://github.com/VoidedKN0X/ctrl-apk).

| App | What it's for | Android | Linux |
| --- | --- | --- | --- |
| AdCtrl | Control your AdGuard Home DNS server | [AdCtrl](https://github.com/VoidedKN0X/AdCtrl) | [AdCtrl-Linux](https://github.com/VoidedKN0X/AdCtrl-Linux) |
| ArrCtrl | Radarr, Sonarr, Prowlarr, Bazarr, qBittorrent, autobrr and Cleanuparr in one app | [ArrCtrl](https://github.com/VoidedKN0X/ArrCtrl) | [ArrCtrl-Linux](https://github.com/VoidedKN0X/ArrCtrl-Linux) |
| AskCtrl | Chat with Claude, OpenAI and your own AI servers, with your own keys | [AskCtrl](https://github.com/VoidedKN0X/AskCtrl) | [AskCtrl-Linux](https://github.com/VoidedKN0X/AskCtrl-Linux) |
| AuthCtrl | Offline two-factor authenticator with an encrypted vault | [AuthCtrl](https://github.com/VoidedKN0X/AuthCtrl) | [AuthCtrl-Linux](https://github.com/VoidedKN0X/AuthCtrl-Linux) |
| BeamCtrl | TV remote for phones with an IR blaster | [BeamCtrl](https://github.com/VoidedKN0X/BeamCtrl) | – |
| BinCtrl | Waste collection calendar for Belgium, with reminders | [BinCtrl](https://github.com/VoidedKN0X/BinCtrl) | [BinCtrl-Linux](https://github.com/VoidedKN0X/BinCtrl-Linux) |
| CallCtrl | Phone app: dialer, call history and in-call screen | [CallCtrl](https://github.com/VoidedKN0X/CallCtrl) | – |
| CameraCtrl | Private camera with RAW (DNG) on every lens | [CameraCtrl](https://github.com/VoidedKN0X/CameraCtrl) | [CameraCtrl-Linux](https://github.com/VoidedKN0X/CameraCtrl-Linux) |
| ChatCtrl | Matrix chat client for matrix.org and self-hosted Synapse | [ChatCtrl](https://github.com/VoidedKN0X/ChatCtrl) | [ChatCtrl-Linux](https://github.com/VoidedKN0X/ChatCtrl-Linux) |
| ClockCtrl | Alarms, timers, stopwatch and world clock | [ClockCtrl](https://github.com/VoidedKN0X/ClockCtrl) | [ClockCtrl-Linux](https://github.com/VoidedKN0X/ClockCtrl-Linux) |
| ContactCtrl | Contacts: browse, edit, import and export | [ContactCtrl](https://github.com/VoidedKN0X/ContactCtrl) | – |
| CordCtrl | Unofficial, native Discord client | [CordCtrl](https://github.com/VoidedKN0X/CordCtrl) | [CordCtrl-Linux](https://github.com/VoidedKN0X/CordCtrl-Linux) |
| CraftyCtrl | Manage Minecraft servers on Crafty Controller | [CraftyCtrl](https://github.com/VoidedKN0X/CraftyCtrl) | [CraftyCtrl-Linux](https://github.com/VoidedKN0X/CraftyCtrl-Linux) |
| DateCtrl | Calendar for the calendars on your phone and your accounts | [DateCtrl](https://github.com/VoidedKN0X/DateCtrl) | [DateCtrl-Linux](https://github.com/VoidedKN0X/DateCtrl-Linux) |
| DiagCtrl | Offline phone tests and reports | [DiagCtrl](https://github.com/VoidedKN0X/DiagCtrl) | – |
| DocCtrl | Private, offline viewer for PDFs, e-books and comics | [DocCtrl](https://github.com/VoidedKN0X/DocCtrl) | [DocCtrl-Linux](https://github.com/VoidedKN0X/DocCtrl-Linux) |
| FilesCtrl | File manager with NFS, SMB, SFTP, FTP and WebDAV | [FilesCtrl](https://github.com/VoidedKN0X/FilesCtrl) | [FilesCtrl-Linux](https://github.com/VoidedKN0X/FilesCtrl-Linux) |
| FluxCtrl | Native Fluxer chat client with voice and video calls | [FluxCtrl](https://github.com/VoidedKN0X/FluxCtrl) | [FluxCtrl-Linux](https://github.com/VoidedKN0X/FluxCtrl-Linux) |
| **FrigateCtrl** (this app) | Watch and review your Frigate NVR cameras | [FrigateCtrl](https://github.com/VoidedKN0X/FrigateCtrl) | [FrigateCtrl-Linux](https://github.com/VoidedKN0X/FrigateCtrl-Linux) |
| GalleryCtrl | Private, offline gallery with an encrypted vault | [GalleryCtrl](https://github.com/VoidedKN0X/GalleryCtrl) | [GalleryCtrl-Linux](https://github.com/VoidedKN0X/GalleryCtrl-Linux) |
| HomeCtrl | Native app for your Home Assistant | [HomeCtrl](https://github.com/VoidedKN0X/HomeCtrl) | [HomeCtrl-Linux](https://github.com/VoidedKN0X/HomeCtrl-Linux) |
| ImmichCtrl | Photos and backup for your Immich server | [ImmichCtrl](https://github.com/VoidedKN0X/ImmichCtrl) | [ImmichCtrl-Linux](https://github.com/VoidedKN0X/ImmichCtrl-Linux) |
| JellyCtrl | Movies, shows, music and Live TV from Jellyfin | [JellyCtrl](https://github.com/VoidedKN0X/JellyCtrl) | [JellyCtrl-Linux](https://github.com/VoidedKN0X/JellyCtrl-Linux) |
| LijnCtrl | Live De Lijn bus and tram departures | [LijnCtrl](https://github.com/VoidedKN0X/LijnCtrl) | [LijnCtrl-Linux](https://github.com/VoidedKN0X/LijnCtrl-Linux) |
| LinkCtrl | Connect your phone and computer (KDE Connect) | [LinkCtrl](https://github.com/VoidedKN0X/LinkCtrl) | [LinkCtrl-Linux](https://github.com/VoidedKN0X/LinkCtrl-Linux) |
| LumenCtrl | Private, offline photo and video editor | [LumenCtrl](https://github.com/VoidedKN0X/LumenCtrl) | [LumenCtrl-Linux](https://github.com/VoidedKN0X/LumenCtrl-Linux) |
| MailCtrl | Email for Gmail and Proton Mail | [MailCtrl](https://github.com/VoidedKN0X/MailCtrl) | [MailCtrl-Linux](https://github.com/VoidedKN0X/MailCtrl-Linux) |
| MapsCtrl | Private, offline maps and navigation | [MapsCtrl](https://github.com/VoidedKN0X/MapsCtrl) | [MapsCtrl-Linux](https://github.com/VoidedKN0X/MapsCtrl-Linux) |
| MemoCtrl | Notes on your Memos server | [MemoCtrl](https://github.com/VoidedKN0X/MemoCtrl) | [MemoCtrl-Linux](https://github.com/VoidedKN0X/MemoCtrl-Linux) |
| NaviCtrl | Music player for Navidrome servers | [NaviCtrl](https://github.com/VoidedKN0X/NaviCtrl) | [NaviCtrl-Linux](https://github.com/VoidedKN0X/NaviCtrl-Linux) |
| NtfyCtrl | Shared ntfy push service for the Ctrl apps, with topics and history | – | [NtfyCtrl-Linux](https://github.com/VoidedKN0X/NtfyCtrl-Linux) |
| PaperCtrl | Scan and browse documents on Paperless-ngx | [PaperCtrl](https://github.com/VoidedKN0X/PaperCtrl) | [PaperCtrl-Linux](https://github.com/VoidedKN0X/PaperCtrl-Linux) |
| PrintCtrl | Bambu Lab printers through Bambuddy, and Spoolman spools | [PrintCtrl](https://github.com/VoidedKN0X/PrintCtrl) | [PrintCtrl-Linux](https://github.com/VoidedKN0X/PrintCtrl-Linux) |
| ProxCtrl | Manage your Proxmox VE server | [ProxCtrl](https://github.com/VoidedKN0X/ProxCtrl) | [ProxCtrl-Linux](https://github.com/VoidedKN0X/ProxCtrl-Linux) |
| RecorderCtrl | Private, offline voice recorder | [RecorderCtrl](https://github.com/VoidedKN0X/RecorderCtrl) | [RecorderCtrl-Linux](https://github.com/VoidedKN0X/RecorderCtrl-Linux) |
| ReelCtrl | Video and music player for the files on your phone and network streams | [ReelCtrl](https://github.com/VoidedKN0X/ReelCtrl) | [ReelCtrl-Linux](https://github.com/VoidedKN0X/ReelCtrl-Linux) |
| RideCtrl | Offline maintenance, fuel and mod log for your vehicles | [RideCtrl](https://github.com/VoidedKN0X/RideCtrl) | [RideCtrl-Linux](https://github.com/VoidedKN0X/RideCtrl-Linux) |
| SeerrCtrl | Request movies and shows on Seerr / Jellyseerr | [SeerrCtrl](https://github.com/VoidedKN0X/SeerrCtrl) | [SeerrCtrl-Linux](https://github.com/VoidedKN0X/SeerrCtrl-Linux) |
| SendCtrl | Send files and text to nearby devices with LocalSend | [SendCtrl](https://github.com/VoidedKN0X/SendCtrl) | [SendCtrl-Linux](https://github.com/VoidedKN0X/SendCtrl-Linux) |
| ShutterCtrl | Remote control and photo transfer for Canon cameras | [ShutterCtrl](https://github.com/VoidedKN0X/ShutterCtrl) | – |
| SkyCtrl | Weather, air quality, pollen and warnings for your places | [SkyCtrl](https://github.com/VoidedKN0X/SkyCtrl) | [SkyCtrl-Linux](https://github.com/VoidedKN0X/SkyCtrl-Linux) |
| SoundCtrl | JBL headphones and speakers, without the account | [SoundCtrl](https://github.com/VoidedKN0X/SoundCtrl) | – |
| SumCtrl | Offline calculator, unit converter and work tools | [SumCtrl](https://github.com/VoidedKN0X/SumCtrl) | [SumCtrl-Linux](https://github.com/VoidedKN0X/SumCtrl-Linux) |
| SynapseCtrl | Administer your Matrix Synapse server | [SynapseCtrl](https://github.com/VoidedKN0X/SynapseCtrl) | [SynapseCtrl-Linux](https://github.com/VoidedKN0X/SynapseCtrl-Linux) |
| TalkCtrl | Cardo intercom settings, radio and updates | [TalkCtrl](https://github.com/VoidedKN0X/TalkCtrl) | – |
| TapoCtrl | Tapo plugs, bulbs and cameras on your home network | [TapoCtrl](https://github.com/VoidedKN0X/TapoCtrl) | [TapoCtrl-Linux](https://github.com/VoidedKN0X/TapoCtrl-Linux) |
| TextCtrl | Private SMS and MMS messaging | [TextCtrl](https://github.com/VoidedKN0X/TextCtrl) | – |
| TrueCtrl | Monitor and manage your TrueNAS server | [TrueCtrl](https://github.com/VoidedKN0X/TrueCtrl) | [TrueCtrl-Linux](https://github.com/VoidedKN0X/TrueCtrl-Linux) |
| TubeCtrl | YouTube without ads, with SponsorBlock, Return YouTube Dislike and DeArrow | [TubeCtrl](https://github.com/VoidedKN0X/TubeCtrl) | [TubeCtrl-Linux](https://github.com/VoidedKN0X/TubeCtrl-Linux) |
| VaultCtrl | Bitwarden and Vaultwarden password manager | [VaultCtrl](https://github.com/VoidedKN0X/VaultCtrl) | [VaultCtrl-Linux](https://github.com/VoidedKN0X/VaultCtrl-Linux) |
| WakeCtrl | Keep the screen awake, per app or while charging | [WakeCtrl](https://github.com/VoidedKN0X/WakeCtrl) | – |
| WrtCtrl | Manage your OpenWrt router | [WrtCtrl](https://github.com/VoidedKN0X/WrtCtrl) | [WrtCtrl-Linux](https://github.com/VoidedKN0X/WrtCtrl-Linux) |

## License

GPL-3.0-only, like FrigateCtrl. © VKNXWorks. FrigateCtrl is an independent app and isn't made by or
affiliated with the Frigate project. Some icons are from Google's Material Symbols (Apache-2.0).

Not possible on Phosh, so not in this version: picture-in-picture (Phosh has no floating windows),
**Hide in screenshots** and **Hide in recent apps** (Phosh offers apps no way to do either; the
setting is kept in settings backups for the Android app), hiding other apps' floating windows over the
lock screen, requiring the phone to be unlocked before a notification's buttons act (Phosh doesn't
offer that to apps; Snooze still needs FrigateCtrl unlocked when its lock is on), big pictures in
notifications (Phosh shows the snapshot as the notification's icon), Android's notification
permission and battery settings (Linux has neither; "Sound and importance" opens the phone's
notification settings), and a share sheet (Share opens the app chooser for the clip instead). **Colour from
wallpaper**: Phosh offers apps no wallpaper colours (Material You), so FrigateCtrl works its tones out
from the accent colour chosen in the phone's settings (libadwaita's system accent) the same way Android
does from its own colour. **The app icon** is the Android one on its dark tile: a
desktop icon can't switch between the light and dark tile with the theme, and Phosh has no themed
(monochrome) icons. **The Theme choice** (System, Light, Dark, Black) stays in Settings: Android
follows the phone, and on Phosh some apps need their own choice.
