#!/bin/sh
# Build the Debian package for a Linux desktop build of Hermes-Agent-Rs.
# Usage: tools/package-linux-deb.sh <amd64|arm64> <version> <binary> <repo-root> <out-dir>
set -eu

ARCH="${1:?usage: package-linux-deb.sh <amd64|arm64> <version> <binary> <repo-root> <out-dir>}"
VER="${2:?version}"
BIN="${3:?binary}"
ROOT="${4:?repo root}"
OUT="${5:?out dir}"

case "$ARCH" in
  amd64|arm64) ;;
  *) echo "unsupported Debian architecture: $ARCH (expected amd64 or arm64)" >&2; exit 2 ;;
esac

test -x "$BIN" || { echo "binary not found or not executable: $BIN" >&2; exit 1; }
test -f "$ROOT/assets/icon.png" || { echo "icon not found: $ROOT/assets/icon.png" >&2; exit 1; }
command -v dpkg-deb >/dev/null 2>&1 || { echo "dpkg-deb is required to build the .deb" >&2; exit 1; }

STAGE="$(mktemp -d)"
chmod 0755 "$STAGE"
trap 'rm -rf "$STAGE"' EXIT
umask 022

mkdir -p "$STAGE/DEBIAN" \
  "$STAGE/usr/bin" \
  "$STAGE/usr/share/applications" \
  "$STAGE/usr/share/icons/hicolor/256x256/apps"

install -m 0755 "$BIN" "$STAGE/usr/bin/hermes-agent-desktop"
install -m 0644 "$ROOT/assets/icon.png" \
  "$STAGE/usr/share/icons/hicolor/256x256/apps/hermes-agent-rs-desktop.png"

cat > "$STAGE/usr/share/applications/com.hunter.hermes-agent-rs.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Hermes Agent (Rust)
Comment=Hermes in Rust: desktop client for the Hermes gateway
Exec=/usr/bin/hermes-agent-desktop
Icon=hermes-agent-rs-desktop
Terminal=false
Categories=Network;Chat;Development;
StartupWMClass=hermes-mobile-desktop
EOF

SIZE="$(du -sk "$STAGE/usr" | cut -f1)"
cat > "$STAGE/DEBIAN/control" <<EOF
Package: hermes-agent-rs
Version: ${VER}
Section: utils
Priority: optional
Architecture: ${ARCH}
Depends: libc6, libx11-6, libxkbcommon0, libgl1, libegl1, libfontconfig1
Installed-Size: ${SIZE}
Maintainer: Hermes-cli-rs <hermes-cli-rs@users.noreply.github.com>
Homepage: https://github.com/Hermes-cli-rs/Hermes-Agent-Rs
License: MIT OR Apache-2.0
Description: Hermes in Rust — desktop client for the Hermes gateway
 Native egui/eframe desktop client for the Hermes gateway, sharing one
 codebase with the Hermes Android app.
EOF

mkdir -p "$OUT"
DEB="$OUT/Hermes-Agent-Rs-v${VER}-linux-${ARCH}.deb"
dpkg-deb --root-owner-group --build "$STAGE" "$DEB"
echo "built $DEB"
