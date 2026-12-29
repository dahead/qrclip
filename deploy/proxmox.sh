#!/usr/bin/env bash
# Sets up qrclip in a Proxmox LXC container. Run as root on the Proxmox host.
#
# Without CTID, or with a free one, it creates a small unprivileged Debian
# container, installs the release binary as a systemd service and prints the
# address to open on the PC. With the CTID of a container that already runs
# qrclip it only replaces the binary, so an edited service file survives.
#
# Settings (environment variables):
#   CTID              container ID (default: the next free one)
#   VERSION           qrclip version, e.g. 0.2.6 (default: the latest release)
#   CT_HOSTNAME       container hostname (default: qrclip)
#   STORAGE           storage for the root disk (default: local-lvm)
#   TEMPLATE_STORAGE  storage for the container template (default: local)
#   FORGE             where to download from: github or codeberg (default: github)
#   BRIDGE            network bridge, address via DHCP (default: vmbr0)
set -euo pipefail

TARGET=x86_64-unknown-linux-musl
DEBIAN_RELEASE=13
PORT=8080

CTID=${CTID:-}
VERSION=${VERSION:-}
CT_HOSTNAME=${CT_HOSTNAME:-qrclip}
STORAGE=${STORAGE:-local-lvm}
TEMPLATE_STORAGE=${TEMPLATE_STORAGE:-local}
FORGE=${FORGE:-github}
BRIDGE=${BRIDGE:-vmbr0}

die() {
    echo "Error: $*" >&2
    exit 1
}

step() {
    echo "==> $*"
}

case $FORGE in
    github)
        REPO_URL=https://github.com/dahead/qrclip
        API_URL=https://api.github.com/repos/dahead/qrclip
        ;;
    codeberg)
        REPO_URL=https://codeberg.org/dahead/qrclip
        API_URL=https://codeberg.org/api/v1/repos/dahead/qrclip
        ;;
    *) die "FORGE must be github or codeberg, got '$FORGE'." ;;
esac

[[ $EUID -eq 0 ]] || die "run this as root on the Proxmox host."
for tool in pct pveam pvesh curl tar sha256sum; do
    command -v "$tool" >/dev/null || die "'$tool' not found; this script is meant for a Proxmox host."
done
[[ $(uname -m) == x86_64 ]] || die "qrclip releases exist for x86_64 only, this host is $(uname -m)."

if [[ -z $VERSION ]]; then
    VERSION=$(curl -fsSL "$API_URL/releases/latest" | grep -o '"tag_name": *"v[^"]*"' | head -n1 | cut -d'"' -f4 || true)
    [[ -n $VERSION ]] || die "could not find the latest release; set VERSION, e.g. VERSION=0.2.6."
fi
VERSION=${VERSION#v}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

archive=qrclip-$VERSION-$TARGET.tar.gz
step "Downloading qrclip $VERSION"
curl -fsSL -o "$work/$archive" "$REPO_URL/releases/download/v$VERSION/$archive" ||
    die "download of $archive failed; does version $VERSION exist?"
curl -fsSL -o "$work/SHA256SUMS" "$REPO_URL/releases/download/v$VERSION/SHA256SUMS" ||
    die "download of the checksums failed."
(cd "$work" && grep -F "  $archive" SHA256SUMS | sha256sum -c --quiet -) ||
    die "checksum of $archive does not match."
tar -xzf "$work/$archive" -C "$work"
files=$work/qrclip-$VERSION-$TARGET

[[ -n $CTID ]] || CTID=$(pvesh get /cluster/nextid)
[[ $CTID =~ ^[0-9]+$ ]] || die "CTID must be a number, got '$CTID'."

install_binary() {
    # A running executable cannot be overwritten in place.
    pct exec "$CTID" -- systemctl stop qrclip 2>/dev/null || true
    pct push "$CTID" "$files/qrclip" /usr/local/bin/qrclip --perms 755
}

start_service() {
    pct exec "$CTID" -- systemctl daemon-reload
    pct exec "$CTID" -- systemctl enable --quiet qrclip
    pct exec "$CTID" -- systemctl restart qrclip
    sleep 2
    if ! pct exec "$CTID" -- systemctl is-active --quiet qrclip; then
        pct exec "$CTID" -- journalctl -u qrclip -n 20 --no-pager >&2 || true
        die "the qrclip service did not start in container $CTID."
    fi
}

container_address() {
    local address=""
    for _ in $(seq 30); do
        address=$(pct exec "$CTID" -- hostname -I 2>/dev/null | awk '{print $1}' || true)
        [[ -n $address ]] && break
        sleep 1
    done
    echo "$address"
}

if pct status "$CTID" &>/dev/null; then
    pct status "$CTID" | grep -q running || pct start "$CTID"
    # Guards against a mistyped CTID: never put the binary into a container that is not a qrclip one.
    pct exec "$CTID" -- test -x /usr/local/bin/qrclip ||
        die "container $CTID exists but has no qrclip; choose a free CTID to create a new one."
    step "Updating qrclip in container $CTID"
    install_binary
    start_service
else
    step "Looking up the Debian $DEBIAN_RELEASE template"
    pveam update >/dev/null
    template=$(pveam available --section system | awk '{print $2}' |
        grep "^debian-$DEBIAN_RELEASE-standard_.*_amd64" | sort -V | tail -n1 || true)
    [[ -n $template ]] || die "no Debian $DEBIAN_RELEASE template available."
    if ! pveam list "$TEMPLATE_STORAGE" | grep -qF "$template"; then
        pveam download "$TEMPLATE_STORAGE" "$template"
    fi

    step "Creating container $CTID ($CT_HOSTNAME)"
    # nesting lets systemd inside an unprivileged container set up the
    # sandbox (private mounts, dynamic user) the service file asks for.
    pct create "$CTID" "$TEMPLATE_STORAGE:vztmpl/$template" \
        --hostname "$CT_HOSTNAME" \
        --ostype debian \
        --cores 1 --memory 128 --swap 0 \
        --rootfs "$STORAGE:2" \
        --net0 "name=eth0,bridge=$BRIDGE,ip=dhcp" \
        --unprivileged 1 --features nesting=1 \
        --onboot 1
    pct start "$CTID"

    step "Installing qrclip"
    install_binary
    pct push "$CTID" "$files/qrclip.service" /etc/systemd/system/qrclip.service --perms 644
    start_service
fi

address=$(container_address)
echo
echo "qrclip $VERSION runs in container $CTID."
if [[ -n $address ]]; then
    echo "Open http://$address:$PORT on the PC."
else
    echo "The container has no IPv4 address yet; check its network (bridge $BRIDGE, DHCP)."
fi
echo "Update later with: CTID=$CTID bash $(basename "$0")"
