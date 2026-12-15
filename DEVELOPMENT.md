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
