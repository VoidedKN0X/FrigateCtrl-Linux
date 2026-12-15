# FrigateCtrl for Linux phones: development

Building, testing and the test hooks. What the app does and how to install it: [README.md](README.md).

Test hooks (every `*_TEST*` variable, screen hooks, test-only options, frame measurements,
`CTRL_BLUR*`) exist only in builds with the `testhooks` cargo feature, which is off by default and
never used by `scripts/build-phone.sh --release` or `scripts/make-release.sh`:
`scripts/build-phone.sh --profile phonetest --features testhooks`, `cargo test --features testhooks`.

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
and `RUST_LOG=frigatectrl=debug` (more log output).

### Long runs and large text (test builds)

`FRIGATECTRL_TEST_SOAK=5` goes back to the first screen and opens the next screen every 5 s, round and round
(`FRIGATECTRL_TEST_SOAK_ONLY=a,b` only those steps; `blank` is a plain page to compare with), to watch memory,
threads and file descriptors over 10 minutes. `FRIGATECTRL_TEST_FONT=1.25` or `CTRL_FONT_SCALE=1.25` scales text
like the system's text size and prints `TEST overflow` lines for anything wider than the window.
`CTRL_TEST_RELEASE=1` reports whether closed screens are freed (release.rs; `=0` keeps their handlers).
`FRIGATECTRL_TEST_CLOSE=<secs>` closes the window after that long (to measure the app hidden or quitting).
`FRIGATECTRL_TEST_FRAMES=12` scrolls the longest visible list for 4 s after 12 s and prints the frame times.
Run these in a private headless phoc (WLR_BACKENDS=headless, temp HOME/XDG, private D-Bus, throwaway keyring).

## Releases

Releases are built by GitHub Actions, not on the PC (`.github/workflows/ci.yml`): bump `version` in
`Cargo.toml`, write the release note as the commit message's body, push to main. The tests run first;
then `scripts/make-release.sh` builds the tarball natively on aarch64 in Alpine edge, and the release is
published with the tarball, its SHA-256 and a build attestation.
