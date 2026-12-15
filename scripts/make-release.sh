#!/bin/sh
# Builds the phone release tarball: FrigateCtrl-Linux-<version>-aarch64-alpine.tar.gz
# (frigatectrl, icon, desktop entry, install.sh).
set -eu
cd "$(dirname "$0")/.."
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sh scripts/build-phone.sh --release
R=target/release-pkg/FrigateCtrl-Linux-$V-aarch64-alpine
rm -rf "$R"; mkdir -p "$R"
cp target/aarch64-unknown-linux-musl/release/frigatectrl "$R/"
cp data/com.vknxworks.FrigateCtrl.desktop data/com.vknxworks.FrigateCtrl.metainfo.xml data/icons/com.vknxworks.FrigateCtrl.png LICENSE "$R/"
cat > "$R/install.sh" <<'INST'
#!/bin/sh
# Installs FrigateCtrl for the current user (no root). Run on the phone:  sh install.sh
# Needs: gtk4.0 libadwaita gnome-keyring gstreamer with gst-plugins-base, -good, -bad, gst-libav and gst-plugins-rs-gtk4
#   sudo apk add gtk4.0 libadwaita gnome-keyring gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav gst-plugins-rs-gtk4 libwebp
set -eu
cd "$(dirname "$0")"
mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
install -m 755 frigatectrl ~/.local/bin/
sed "s#^Exec=frigatectrl#Exec=$HOME/.local/bin/frigatectrl#" com.vknxworks.FrigateCtrl.desktop > ~/.local/share/applications/com.vknxworks.FrigateCtrl.desktop
install -m 644 com.vknxworks.FrigateCtrl.png ~/.local/share/icons/hicolor/256x256/apps/
pkill -x frigatectrl 2>/dev/null || true
gtk4-update-icon-cache -q -t -f ~/.local/share/icons/hicolor 2>/dev/null || true
update-desktop-database -q ~/.local/share/applications 2>/dev/null || true
echo "FrigateCtrl installed. Open it from the app grid."
INST
chmod +x "$R/install.sh"
tar -czf "$R.tar.gz" -C target/release-pkg "$(basename "$R")"
sha256sum "$R.tar.gz" | sed 's# .*/#  #' > "$R.tar.gz.sha256"
echo "$R.tar.gz"
