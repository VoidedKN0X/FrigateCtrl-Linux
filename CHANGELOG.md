# Changelog

What changed in each release of FrigateCtrl for Linux, newest first. Every release on the [Releases page](https://github.com/VoidedKN0X/FrigateCtrl-Linux/releases) has the same notes, with the download and its SHA-256.

This file follows the release list in the app's AppStream metadata (`data/com.vknxworks.FrigateCtrl.metainfo.xml`), which is what GNOME Software shows.

## v1.0.40 (2027-01-02)

**Improved:** With the phone on its side and the keyboard open, the field you type in stays in sight in a few more cases.

**Under the hood:** the libraries for the connection to the keyring are up to date. When a server sends FrigateCtrl on to another address, that address is no longer told where it came from.

## v1.0.39 (2027-01-01)

**When the server fails while you watch a recording.** FrigateCtrl now says that the video stopped, with a button to try again, and keeps the place. Before, it went on with the next hour, as if this one had ended.

**Connecting for the first time.** When the secure connection fails, the page says so in plain words and how to connect to a server without one.

**Smaller things.** The title "Vous" no longer breaks in two with large text. In German, French and Dutch the zoom is written with a comma.

**Settings saved for the first time are always kept.** Rarely, a file that was read at the very moment it was first saved counted as unreadable until the next start. That was found in a test, never seen in the app.

Seen on a PC with the phone's system, with a made-up server: a server that fails halfway, an hour's end going on into the next one by itself; 14 pages in German and French on a screen of 360 points, also with larger text; starting with the app lock's file cut short, missing and damaged: FrigateCtrl stayed locked; 400 starts, half of them on one processor core and half of them with the app lock on. On a Fairphone 6: the update from the version before with a PIN, a wrong and the right PIN, and five locked starts. Not seen on the phone itself: recordings.

## v1.0.38 (2026-12-31)

**A recording that stays stuck.** When the phone's video chip gives no picture for ten seconds, although the film is there, FrigateCtrl now says "The video stopped." "Try again" plays it with the processor instead of the video chip, and so does a jump to another place. A server that is slow to send the film doesn't count as stuck.

**Fixed: "Try again" went away.** After a playback error on the timeline, a jump to another moment took the message and its button away while nothing played. They now stay until the recording plays again or you go to another hour, and "Try again" plays from the place you jumped to.

Seen on a PC with the phone's system and a made-up server: a recording that couldn't be opened, a jump, and "Try again" once the server answered again; the same with a jump to another hour; a player that hangs, and a jump after it; every page in German and French on a screen of 360 points; the settings page at rest without processor time, and the camera list, which fetches new pictures, with at most 570 ms in 30 seconds. On a Fairphone 6: the update from 1.0.37 with a PIN, a wrong and the right PIN, three fresh starts, and made-up exports: with a playback error, with a server that stops sending for a while, and one that gets stuck. The stuck one was seen there with a test build only, because the released version already gives the films known to get stuck to the processor. Not tried: a real camera, a real Frigate server, and a stuck film in the released version.

## v1.0.37 (2026-12-31)

**Fixed: the microphone could stay on after a talk.** Since version 1.0.0 the microphone could stay on after you ended a talk with a camera, until FrigateCtrl was closed, and the camera kept receiving the sound. Now both end when the talk ends: when you stop it, leave the page, open another app, or the app locks.

**Films that got stuck after a jump.** On the Fairphone 6, small H.264 films of one kind (baseline profile, level 3) showed no picture any more after a jump. The processor now reads those; other H.264 films still use the video chip.

**Talking when the sound service is stuck.** With a sound service that does not answer, starting a talk stood still. Now it says within about two seconds that the microphone cannot be used.

A small point: the connection for push notifications ends at once when you turn push off or choose another server.

Seen on a PC with the phone's system: a talk with a stand-in camera and a test sound (before, the camera still received sound 20 seconds after the end; now none), the sound service missing, not answering and normal, push turned off with a stand-in server, and every page in German and French on a screen of 360 points. On a Fairphone 6: the update from 1.0.36 with a PIN, a wrong and the right PIN, three fresh starts, and two made-up films, one of each kind, with three jumps and back to the start. Not tried: a real camera, a real microphone and a real Frigate server.

## v1.0.36 (2026-12-31)

**Fixed: films that got stuck on the Fairphone 6.** After a jump, the phone's video chip gets stuck with films of some sizes and formats, for example 640 x 352. The processor now reads those.

**New: Try again.** When a recording or an export stops by itself, the picture says so, with a button that opens it again at the same place.

**Fixed: Settings after reading a file.** The page went on showing the old choices until it was opened again; now it shows the new ones at once.

**Fixed: the history on a narrow screen.** With larger text on a screen of 360 points, the page was a little wider than the screen and the camera's name was cut off.

**Fixed: a rare crash.** FrigateCtrl could, rarely, close by itself while a window to save a file closed.

Checked on a Fairphone 6 with a made-up server: exports of 640 x 352 and 1280 x 720 and a recording of 1280 x 720, each with jumps; an export made to stop for the test, with Try again and another jump; the update from the last version with a PIN, a wrong and the right PIN. On a PC with the phone's system: the same message in the history, settings to a file and back, every page in German and French on a screen of 360 points, and the pages at rest. Not tried: a real Frigate server, and a film that gets stuck by itself.

## v1.0.35 (2026-12-31)

**Fixed: two panels with the phone on its side.** The switches of a camera and the choice of a profile were higher than the screen, and the last lines couldn't be reached. They now scroll, and the close button stays in sight. The panel with the profiles can also be dragged shut.

**Better: long profile names.** In the panel they go on to a second line. On the cameras page the button with the profile stays on one line, and you can move the row sideways to read the rest.

**Easier to compare:** when you add a server with its own certificate, the fingerprint is shown in groups of four.

Checked on a PC with the phone's system and made-up data: both panels opened upright and on their side, turned while open, scrolled with a (simulated) finger to the last line, in English and German, at normal and twice the text size, also on a screen of 360 points; a long profile name moved to its last letter. On a Fairphone 6: updated from the last version with an app PIN, a wrong and the right PIN, five starts, and the profiles in a window as large as the turned screen. Not tried: turning the phone itself, a real finger on the screen.

## v1.0.34 (2026-12-30)

**Fixed: "Forgot PIN?" asks the keyring first.** When the phone's keyring stayed shut, what FrigateCtrl keeps on the phone could already be erased although the app lock stayed on. Now nothing is erased until the keyring is open.

**Fixed on narrow screens:** at a width of 360 points the history and the exports were a little wider than the screen. They now fit.

Checked on a PC with the phone's system and made-up data: "Forgot PIN?" with the phone's question refused, the keyring's question closed, not answered, and answered after 25 seconds, and with the PIN typed in the meantime; the pages on a screen of 360 points, in German and French, also with large text. On a Fairphone 6: updated from the last version with an app PIN, a wrong and the right PIN, five starts. Not tried: a real finger on the screen.

## v1.0.33 (2026-12-30)

**Fixed:** when you closed the question for the keyring's password, "Retry" under "Can't reach Frigate" did nothing. It now asks for the password once more.

**Fixed:** a recording could stand still for good when you jumped to another place while it was being opened again after a dead connection.

Checked on a PC with the phone's system and a made-up server: the keyring's password refused, "Retry", the password, and the cameras are there; 400 starts one after another, half of them with the app lock on and half on one processor core. On a Fairphone 6: updated from the last version with an app PIN, a wrong and the right PIN, five starts, and the menu of an event in German with large text. Not tried: a real finger on the screen.

## v1.0.32 (2026-12-30)

**Better:** when your sign-in is gone or can't be opened any more, the page has a "Log in" button. Before, there was only "Try again", which didn't help.

**Fixed:** a PIN typed while the phone asks for the keyring's password now says "Waiting for the keyring", and FrigateCtrl opens by itself after the answer.

**Fixed:** at the largest text size the menu of an event (mark, save, share, export) opens again; in German nothing showed when you tapped it. Its lines now wrap instead of being wider than the screen.

**Better with large text:** names, times and values go on in a second or third line instead of being cut off, and the names in the tab bar are shown whole.

Checked on a PC with the phone's system and made-up data: the keyring's password asked and answered late, also with a PIN typed in the meantime; the pages in German with large text and long names; 400 starts one after another, half of them with the app lock on and half on one processor core. On a Fairphone 6: updated from the last version with an app PIN, a wrong and the right PIN, five starts. Not tried: a real finger on the screen.

## v1.0.31 (2026-12-30)

A damaged camera picture could keep the processor busy for minutes: such a picture is now left out, also from the notification (seen on a PC with the phone's system, not on a phone). On its side, the page for your PIN goes back to its top after a wrong PIN, so you see "Wrong PIN".

## v1.0.30 (2026-12-29)

At twice the text size FrigateCtrl's pages fit: camera names, page titles and headings take two lines instead of ending in "…", and a setting's value stands under its name. Motion search has its choice of hours back, and with the phone on its side you can scroll to it and to "Search". The live wall shows two cameras beside each other on its side and whole portrait cameras. Locked with the phone on its side, the lock page starts at its top. With a real keyboard, Enter on the lock page gives your PIN. "Forgot PIN?" says what it waits for, and does nothing when FrigateCtrl was opened or locked again in the meantime.

## v1.0.29 (2026-12-29)

Zooming a camera's picture, with a double tap or two fingers, goes to the spot you touch. Before, it always went to the top left corner.

Two fingers on the timeline of the history zoom it in and out, as the line above it says. Before, only the plus and minus buttons did. If the first finger has already moved the timeline, it stays a move.

A swipe up or down on the timeline no longer changes the time. And when the phone takes the finger over in the middle of a swipe, the timeline stays where it is instead of running on.

Checked on a PC with the phone's system, a made-up Frigate server and a stand-in for the touch screen: zooming and moving the picture of a camera, zooming the timeline in and out, dragging it slowly and quickly, tapping it, a swipe the phone takes over, swiping back from the edge of the screen, typing in low windows at normal and twice the text size, and 100 starts in a row. Checked on a Fairphone 6, also with a made-up server: the update from 1.0.28 with an app PIN, a wrong PIN, a zoomed camera and the history. Not tried: a real finger, and a real camera; for cameras that can move, it was not checked that the commands arrive.

## v1.0.28 (2026-12-29)

**Fixed:** With the keyboard open or the phone on its side, the field you are typing in stays in sight. This goes for the server's address, user name and password, and for renaming an export. In very low windows a field could disappear below the edge. Long menus and questions scroll to their last line there, so their buttons can always be reached.

Checked on a PC with the phone's system and a made-up Frigate server: typing in windows down to 124 points high at normal and twice the text size, all pages upright, on their side and in low windows, scrolling, tapping, dragging the timeline and marking events with a made-up finger, the app lock with a wrong and a right PIN and during a PIN change, and 100 starts in a row. Checked on a Fairphone 6, also with a made-up server: the update from 1.0.27 with an app PIN, changing the PIN, opening a camera, playing the history and marking an event with a swipe. Not tried: a real Frigate server, a real finger on the fingerprint reader, and turning the phone itself.

## v1.0.27 (2026-12-28)

**Fixed: turning the phone no longer pauses a recording, and sideways the history shows the picture and its controls together.** Before, turning also put the zoom of the timeline back, and a part of the controls was below the screen. When you leave the history the recording is let go for good; before, it was opened once more in the background. When the keyring's password prompt was closed, typing your PIN brings it up again; before, FrigateCtrl had to be restarted. In large text the answers of a question and long lines are whole, and sideways your picture on the page "You" is no longer a wide bar. The app lock's PIN is kept more carefully: when the phone's storage is full or its keyring doesn't take a new PIN, FrigateCtrl says so and your old PIN keeps working, and your PIN and sign-in stay when the phone's keyring service, gnome-keyring, is replaced by its successor oo7. A rare case in which the app wouldn't have opened is gone; it was found in another Ctrl app and never seen in FrigateCtrl. Tested on a PC with the phone's system and a made-up server: all of this, a full storage, "Forgot PIN?" and 100 starts in a row. On a Fairphone 6: the update from 1.0.26 with a PIN, and the history. Not tried: a real Frigate, a real finger, going back by swipe while a recording plays, and turning the phone itself.

## v1.0.26 (2026-12-28)

**Fixed: when Frigate refuses something, you see why on the open sheet.** Before, the message was hidden behind it; seen on a PC with the published 1.0.23 and a made-up server. When marking as reviewed is refused, the list goes back to what Frigate has; before, it kept the change. A swipe to the right over an event marks it after about a quarter of the width; before, it took half. A swipe that is cut off half-way, for example because the app locks, no longer marks anything. With large text, "Mark all" and the filters above the events stay on the screen. Tried on a PC with the phone's system and a made-up server, and the update on a Fairphone 6; not with a real Frigate.

## v1.0.25 (2026-12-27)

**Fixed:** A password that Frigate refused is no longer sent again by itself, also not by the checks in the background: you are told once, and "Retry" or opening the app sends it once more. Before, it could go out again at every request, which can block your address or account. Several requests at once now lead to one login instead of one each. The page of a proxy or of a Wi-Fi that wants a sign-in is no longer taken for a refusal by Frigate; the app says that something else answered. When a saved login is damaged, the app says so and offers to log in again. When the app lock comes on while your PIN is being checked or while "Turn off app lock" is still at work, the lock now stays on and the PIN is asked again; before, the lock could go off anyway (found by reading the code). Unlocking with your fingerprint: the app asks for your finger on every lock while it is in front, stops asking when you leave it, and tries once more when another program has the reader. When you leave Settings while it asks for your finger to turn this on, it stays off. After this update the app asks for your PIN once before your fingerprint opens it again. An open menu of an export no longer closes by itself when the list refreshes (found by reading the code), and holding a button for a moment meanwhile still counts as a tap. The account button has a name for screen readers. Short messages at the bottom are no longer broken inside a word, and long ones stay inside their frame. With very large text, pages are no longer wider than the screen: long words go on a second line. The page to pick a date is in your phone's language, has arrows for the year, and fits the screen in large text. Checked with a stand-in server on a Fairphone 6 and on a PC with the phone's system; the fingerprint only with a stand-in reader, not with a real finger. A real Frigate server hasn't been tried.

## v1.0.24 (2026-12-26)

**Fixed:** After a tap on a switch in Notifications, such as "Alerts while locked", that page could disappear and the start page showed instead; now the page stays, at the same place. FrigateCtrl now says so when something can't be saved, for example because the phone's storage is full: a setting, settings read from a file, or "Snooze 1 h" on a notification. With a full phone, your login could stay readable without the PIN although "Alerts while locked" said Off, until the next unlock (found by reading the code); now that switch goes back when it can't be saved, and your login stays encrypted the way the switch says. Tried on a Fairphone 6 with a stand-in Frigate server and a made-up login.

## v1.0.23 (2026-12-26)

**Fixed:** With fingerprint unlock on, you can type your PIN while FrigateCtrl waits for your finger. Before, the number keys did nothing for up to 30 seconds. Turning on fingerprint unlock asks for your PIN first. Tried on the phone with a stand-in server and a stand-in reader, not with a real finger: the PIN while waiting for a finger, a wrong PIN, Cancel, and the update from 1.0.22 with a PIN.

## v1.0.22 (2026-12-26)

**Fixed:** With a proxy set on the phone (http_proxy), recordings didn't play and showed "Playback error": the app hands them to its player through an address on the phone itself, and that went to the proxy too. Seen on a phone with 1.0.21; in this version a recording plays, pauses and jumps with the same setting. Exports and previews are played the same way, but weren't tried with a proxy. A jump in a recording now gets up to 10 seconds, instead of 5, before the player starts again at the new place, so a slow server isn't taken for a stuck one (not tried with a slow server). Tried with a stand-in server and made-up recordings, not with a real Frigate.

## v1.0.21 (2026-12-25)

**Fixed:** Two jumps close together in a recording no longer stop it. In 1.0.20 one tap on the timeline while a recording plays could be enough: the picture then stood still for good. In 1.0.19 two quick taps on "-10s" could hang the whole app. Jumps now go one after the other, and of those that wait only the newest is done. Tried on a phone with a made-up recording, three starts: a tap on the timeline, a quick double "-10s", dragging the timeline, and leaving the page during a jump. It played on each time, and also after opening the page again (two starts). Not tried with a real Frigate server.

## v1.0.20 (2026-12-25)

**Fixed:** A damaged settings, server or lock file is now kept under another name and you are told once; it used to be treated as empty. If the lock can't be read, the app asks for the lock first. After turning the app lock on or off you see the settings again; the page before them could show instead. Logging out says so when nothing could be saved, and you stay signed in. A sound service that doesn't answer no longer freezes the app while you watch a camera. The PIN keys stay where they are when a message appears. The phone gives a short vibration on PIN keys, tabs and switches, as in the Android app.

## v1.0.19 (2026-12-25)

Live view kept streaming from your server while FrigateCtrl was locked or behind another app. It now stops at once and starts again after you unlock or come back. Talking to a camera and playing recordings stop then too; those two we could not try with a real camera yet.

## v1.0.18 (2026-12-24)

**Fixed:** the app lock now covers everything of FrigateCtrl, open dialogs included. After unlocking, what was open is still there.
Fixed: opening a menu no longer counts as leaving the app, so it doesn't lock FrigateCtrl.
Fixed: FrigateCtrl tries all addresses a server name has side by side, so one that doesn't answer no longer holds up the others.
Fixed: Settings stays open after you turn the app lock on or off.
Fixed: long values in Settings, the time of an export and the line under "Cameras" are no longer cut off.

## v1.0.17 (2026-12-24)

After wrong PINs, the wait goes on while FrigateCtrl is closed, and a wait that is over no longer starts again when you open FrigateCtrl again.

## v1.0.16 (2026-12-24)

When the phone's keyring doesn't answer, FrigateCtrl no longer shows you as signed out: it says so, keeps your saved login and goes on by itself when the keyring answers. A PIN that couldn't be checked is no longer called wrong and doesn't count. The Exports tab does far less work while an export is being made, and pull down to refresh also works on short lists.

## v1.0.15 (2026-12-23)

New: Faces. See who Frigate knows, say who a face is, add, rename or delete people. Explore can be narrowed to a recognised name or number plate.

## v1.0.14 (2026-12-23)

Notifications, History and the PIN screen fit with large text. "Forgot PIN?" forgets your server first and takes the app lock off last; if it is interrupted, FrigateCtrl finishes it at the next start.

## v1.0.13 (2026-12-22)

Scrolling through Explore no longer stops for a moment when older objects are added, the zoom and focus buttons have their names in Dutch, French and German, and the note over a camera picture no longer runs under the sound and fullscreen buttons.

## v1.0.12 (2026-12-22)

Messages about a failed connection or a file that cannot be read or written no longer show the system's own text such as "Connection refused (os error 111)": they say what happened in plain words, in English, Dutch, French and German.

## v1.0.11 (2026-12-22)

Scrolling the Cameras tab no longer stutters when new camera pictures arrive: they are now prepared in the background.

## v1.0.10 (2026-12-22)

The tab bar now blurs what is behind it, so camera pictures and text no longer show sharp through it. FrigateCtrl stops refreshing camera pictures while it is behind another app or the phone is locked. Connection problems are explained in plain words in every language. Tapping the tab you are on scrolls back to the top; messages at the bottom wrap instead of being cut off.

## v1.0.9 (2026-12-18)

The app lock is harder to get around: it stays on when its settings file is removed, the wait after wrong PINs survives a restart, the app locks when the phone's screen locks. Messages appear above the tab bar. Recordings play with their sound again after you watched a live view without sound.

## v1.0.8 (2026-12-16)

Final review on a real phone: layout and text fixes (labels no longer cut off, in all four languages), lower idle CPU use where found, and screenshots for GNOME Software. Details in the commits.

## v1.0.7 (2026-12-15)

The floating tab bar sits lower: 12 px above the bottom edge instead of higher up, with lists, mini player, buttons and toasts moved along.

## v1.0.6 (2026-12-15)

Full review: memory leaks fixed, lower idle battery use, smoother scrolling with the Android blur, text grows with the system text size, no keyboard popping up on page open, a "Run in the background" switch where the app can run in the background, translations and dates in your language, and many smaller look and stability fixes.

## v1.0.5 (2026-12-14)

Can hand its notifications to NtfyCtrl, the shared ntfy service: one small background process for all Ctrl apps instead of each app staying resident. Notifications look exactly the same. Without NtfyCtrl the app works on its own as before.

## v1.0.4 (2026-12-14)

Screens line up with the Android app: content and top bars 20 px from both edges, no doubled top bar padding.

## v1.0.3 (2026-12-14)

The Ctrl Tonal look of the Android app: colours from one tone (colour from the system accent by default), floating tab bar, new cards and top bars, new app icon, system fonts.

## v1.0.2 (2026-12-14)

History no longer runs wider than the screen; export status shows READY correctly; app icon shows right after install.

## v1.0.1 (2026-12-13)

A keyring that failed to answer could make the app replace its encryption key (losing saved data) or stop the app PIN from working; now it waits and asks you to unlock the keyring.

## v1.0.0 (2026-12-13)

First release.
