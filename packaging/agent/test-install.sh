#!/bin/bash
set -eu -o pipefail

if [[ $# != 2 || $1 != --yes-modify-this-machine ]]; then
    echo "Disposable systemd hosts only: $0 --yes-modify-this-machine <binary>" >&2
    exit 2
fi
[[ $(id -u) == 0 && -f $2 ]] || { echo "Need root and a binary." >&2; exit 1; }
dir=$(dirname -- "$0")
binary=$2
name=pr-monitor-agent
bin=/usr/local/bin/$name
unit=/etc/systemd/system/$name.service
config=/etc/$name
runtime=/run/$name
member=pm-member-$$
outsider=pm-other-$$
created=()
trap 'echo "Failed at line $LINENO: $BASH_COMMAND" >&2' ERR
set -E

cleanup() {
    for user in "${created[@]}"; do
        userdel "$user"
    done
}
trap 'cleanup' EXIT

require_clean_host() {
    for path in "$bin" "$unit" "$config" "$runtime" \
        "/etc/systemd/system/multi-user.target.wants/$name.service"; do
        [[ ! -e $path && ! -L $path ]]
    done
    if getent passwd "$name" || getent group pr-monitor || systemctl cat "$name.service" &>/dev/null; then
        echo "Found an existing service, account or group." >&2
        exit 1
    fi
}

check_service() {
    systemctl is-enabled "$name.service"
    systemctl is-active "$name.service"
    pid=$(systemctl show -p MainPID --value "$name.service")
    (( pid > 1 ))
    [[ $(stat -c %U:%G "/proc/$pid") == "$name:pr-monitor" ]]
    [[ $(readlink "/proc/$pid/exe") == "$bin" ]]
    [[ $(stat -c %U:%G:%a "$runtime") == "$name:pr-monitor:750" ]]
    [[ -S $runtime/agent.sock ]]
    [[ $(stat -c %U:%G:%a "$runtime/agent.sock") == "$name:pr-monitor:660" ]]
    [[ $(stat -c %U:%G:%a "$bin") == root:root:755 ]]
    [[ $(stat -c %U:%G:%a "$unit") == root:root:644 ]]
    [[ $(stat -c %U:%G:%a "$config") == root:root:755 ]]
    if [[ -e $config/config.json ]]; then
        [[ $(stat -c %U:%a "$config/config.json") == root:644 ]]
    fi
    cmp "$binary" "$bin"
    cmp "$dir/$name.service" "$unit"
    grep -Eq '^CapBnd:[[:space:]]+0+$' "/proc/$pid/status"
    grep -Eq '^NoNewPrivs:[[:space:]]+1$' "/proc/$pid/status"
    [[ $(readlink "/proc/$pid/ns/net") == "$(readlink /proc/self/ns/net)" ]]
    nsenter -t "$pid" -m -- runuser -u "$name" -- sh -ec '
        cat /proc/1/cmdline /proc/stat /proc/self/mountinfo >/dev/null
        ls /sys/class/net/lo /sys/fs/cgroup >/dev/null
        stat -f / /home /tmp >/dev/null
    '
}

check_connect() {
    local rc=0
    runuser -u "$outsider" -- timeout 5 "$bin" connect </dev/null || rc=$?
    [[ $rc == 11 ]]
    # Keep stdin open until hello. EOF would let connect exit before the reply.
    runuser -u "$member" -- timeout 10 python3 - "$bin" <<'PY'
import json
import subprocess
import sys

with subprocess.Popen([sys.argv[1], "connect"], stdin=subprocess.PIPE,
                      stdout=subprocess.PIPE) as client:
    try:
        if client.stdout.readline() != b"PR-MONITOR-AGENT/1\n":
            sys.exit("Missing protocol header")
        if json.loads(client.stdout.readline())["type"] != "hello":
            sys.exit("Missing hello")
    finally:
        client.stdin.close()
    if client.wait(timeout=3) != 0:
        sys.exit("connect failed on EOF")
PY
}

test_install() {
    "$dir/install.sh" "$binary" --user "$member"
    systemd-analyze verify "$unit"
    check_service
    check_connect
}

test_upgrade() {
    local old_pid=$pid old_inode
    old_inode=$(stat -c %i "$bin")
    SUDO_USER=$member "$dir/install.sh" "$binary"
    check_service
    [[ $pid != "$old_pid" && $(stat -c %i "$bin") != "$old_inode" ]]
    check_connect
}

test_uninstall() {
    "$dir/uninstall.sh"
    require_clean_host
    "$dir/uninstall.sh"
    id "$member"
    id "$outsider"
}

require_clean_host
for user in "$member" "$outsider"; do
    useradd -M -N "$user"
    created+=("$user")
done
test_install
test_upgrade
test_uninstall
echo "Installation, upgrade and removal passed."
