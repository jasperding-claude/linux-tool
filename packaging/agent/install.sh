#!/bin/bash
set -eu -o pipefail
umask 022

name=pr-monitor-agent
bin=/usr/local/bin/$name
unit=/etc/systemd/system/$name.service
config=/etc/$name
socket=/run/$name/agent.sock
tmp=
reservation=
step=initialization
rc=0

trap '
    rc=$?
    if (( rc != 0 )); then
        echo "Installation failed during: $step (exit $rc)" >&2
    fi
    if [[ -n $reservation && -d $reservation ]]; then
        rm -f "$reservation/.managed"
        rmdir "$reservation"
    fi
    if [[ -n $tmp ]]; then rm -f -- "$tmp"; fi
' EXIT

stage() { step=$1; echo "==> $step"; }
fail() { echo "$*" >&2; exit 1; }

stage "Check arguments, root and systemd"
if [[ $# == 1 ]]; then
    login=${SUDO_USER:-}
    if [[ $login == root ]]; then login=; fi
elif [[ $# == 3 && $2 == --user && -n $3 ]]; then
    login=$3
else
    fail "Usage: $0 <binary> [--user <SSH user>]"
fi
[[ $(id -u) == 0 ]] || fail "Run as root."
systemctl show --property=Version --value
if [[ -n $login ]]; then
    [[ $login != -* && $login != "$name" && $(id -un -- "$login") == "$login" ]] ||
        fail "Invalid SSH user: $login"
fi
source_unit=$(dirname -- "$0")/$name.service
[[ -f $source_unit && -f $1 ]] || fail "Missing binary or $source_unit"

stage "Check Linux and ELF architecture"
[[ $(uname -s) == Linux ]] || fail "Linux required."
# Read ELF64 little-endian e_machine directly so minimal hosts need no binutils.
header=$(od -An -tx1 -N20 -- "$1" | tr -d ' \n')
case "$(uname -m):${header:0:12}:${header:36:4}" in
    x86_64:7f454c460201:3e00|aarch64:7f454c460201:b700|arm64:7f454c460201:b700) ;;
    *) fail "Expected a matching x86_64 or arm64 Linux ELF binary." ;;
esac

stage "Reserve installation paths and create the system group and user"
# Reserve these names before making changes so retries can resume a partial install.
if [[ ! -f $config/.managed ]]; then
    for path in "$config" "$bin" "$unit" "/run/$name"; do
        [[ ! -e $path && ! -L $path ]] || fail "Already exists: $path"
    done
    if getent passwd "$name" || getent group pr-monitor || systemctl cat "$name.service" &>/dev/null; then
        fail "Refusing to take over an existing account, group or service."
    fi
    reservation=$(mktemp -d "$config.XXXXXX")
    touch "$reservation/.managed"
    chmod 0755 "$reservation"
    mv -T "$reservation" "$config"
    reservation=
fi
getent group pr-monitor >/dev/null || groupadd --system pr-monitor
if ! getent passwd "$name" >/dev/null; then
    nologin=$(command -v nologin)
    useradd --system --gid pr-monitor --no-create-home --home-dir /nonexistent \
        --shell "$nologin" "$name"
fi

[[ $(id -gn "$name") == pr-monitor && $(id -u "$name") != 0 ]] ||
    fail "Unexpected service account."

stage "Install binary and check version"
# Rename within the same filesystem even when the old executable is running.
mkdir -p /usr/local/bin
tmp=$(mktemp "$bin.XXXXXX")
install -m 0755 -- "$1" "$tmp"
"$tmp" --version
mv -fT -- "$tmp" "$bin"
tmp=

stage "Install systemd unit and reload systemd"
tmp=$(mktemp "$unit.XXXXXX")
install -m 0644 -- "$source_unit" "$tmp"
mv -fT -- "$tmp" "$unit"
tmp=
systemctl daemon-reload

if [[ -n $login ]]; then
    stage "Add $login to pr-monitor"
    usermod -aG pr-monitor -- "$login"
else
    echo "To grant access, run as root: usermod -aG pr-monitor <SSH-user>"
fi
echo "Group changes require a new SSH login. Close any SSH ControlMaster connection first."

stage "Scan running runners (none required)"
"$bin" runner scan

stage "Enable and restart $name"
systemctl enable "$name.service"
systemctl restart "$name.service"

stage "Wait for the socket and print status"
for ((i=0; i<20; i++)); do
    if [[ -S $socket ]] && timeout -k 1 3 "$bin" status; then
        exit 0
    fi
    sleep 0.5
done
fail "Service not ready. Check journalctl -u $name.service"
