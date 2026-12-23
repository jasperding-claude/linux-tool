#!/bin/bash
set -eu

name=pr-monitor-agent
config=/etc/$name
unit=/etc/systemd/system/$name.service

stage() { step=$1; echo "==> $step"; }
stage "Check root and installation marker"
trap 'echo "Uninstall failed during: $step" >&2' ERR
[[ $(id -u) == 0 ]] || { echo "Run as root." >&2; exit 1; }
if [[ ! -f $config/.managed ]]; then
    echo "No managed installation found. Nothing removed."
    exit 0
fi

stage "Stop, disable and remove the unit"
if [[ -f $unit ]]; then
    systemctl disable --now "$name.service"
    rm -f "$unit"
fi
systemctl daemon-reload

stage "Remove binary and runner configuration"
rm -f "/usr/local/bin/$name" "$config/config.json"

stage "Remove service account and group"
if getent passwd "$name" >/dev/null; then
    userdel "$name"
fi
if getent group pr-monitor >/dev/null; then
    groupdel pr-monitor
fi
rm -f "$config/.managed"
# Keep any unrelated files the administrator placed here.
rmdir --ignore-fail-on-non-empty "$config"
