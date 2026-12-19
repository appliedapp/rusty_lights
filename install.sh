#!/bin/sh
# RustyLights installer
# Usage: curl -sSL https://raw.githubusercontent.com/appliedapp/rusty_lights/main/install.sh | sudo sh
set -e

REPO="appliedapp/rusty_lights"

# Detect architecture
ARCH=$(dpkg --print-architecture 2>/dev/null || uname -m)
case "$ARCH" in
    arm64|aarch64)  DEB_ARCH="arm64" ;;
    armhf|armv7l)   DEB_ARCH="armhf" ;;
    amd64|x86_64)   DEB_ARCH="amd64" ;;
    *)
        echo "Error: Unsupported architecture: $ARCH"
        exit 1
        ;;
esac

echo "Detecting architecture: $DEB_ARCH"

# Find the package of the latest release. Its name contains a package revision,
# so it cannot be derived from the version.
URL=$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" \
    | grep -o "\"browser_download_url\": *\"[^\"]*_${DEB_ARCH}\.deb\"" | cut -d'"' -f4 | head -n 1) || true
if [ -z "$URL" ]; then
    echo "Error: Could not find a package for $DEB_ARCH in the latest release" >&2
    exit 1
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
DEB="$TMP/rusty-lights.deb"

echo "Downloading $URL ..."
if ! curl -fsSL -o "$DEB" "$URL"; then
    echo "Error: Download failed" >&2
    exit 1
fi

# Keep an existing configuration. dpkg would ask otherwise, but nobody can answer
# when this script is piped into sh.
echo "Installing..."
dpkg -i --force-confold "$DEB" </dev/null

echo ""
echo "Done! Edit /etc/rusty_lights.conf, then:"
echo "  sudo systemctl enable --now rusty_lights"
