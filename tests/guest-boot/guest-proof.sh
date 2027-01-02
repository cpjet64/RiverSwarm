#!/bin/sh
# Alpine runs this once from the installer and then from the installed BusyBox init.
set -eu
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
exec </dev/ttyS0 >/dev/ttyS0 2>&1
stage=userspace
trap 'printf "\nRS02 failed %s\n" "$stage"; sleep 600' EXIT

check_mount() {
    device=$(cat /sys/class/block/vda1/dev)
    awk -v dev="$device" -v path="$1" '
        $3 == dev && $5 == path && $6 ~ /^rw,/ && / - ext4 / { ok=1 }
        END { exit !ok }' /proc/self/mountinfo
}

new_payload() {
    [ ! -e "$1" ]
    dd if=/dev/urandom of="$1" bs=4096 count=1
    sync
}

digest() {
    [ -f "$1" ] && [ "$(wc -c < "$1")" -eq 4096 ] || return 1
    result=$(sha256sum "$1") || return 1
    printf '%s' "${result%% *}"
}

[ "$(uname -m)" = x86_64 ]
[ "$(cat /etc/alpine-release)" = 3.22.8 ]
boot_id=$(cat /proc/sys/kernel/random/boot_id)
root=
if [ -f /guest-install.sh ]; then
    phase=install
    root=/target
else
    if [ -e /sys/class/block/sr0/size ]; then [ "$(cat /sys/class/block/sr0/size)" = 0 ]; fi
    [ "$(cat /proc/1/comm)" = init ]
    grep -qw root=/dev/vda1 /proc/cmdline
    phase=mutate
    if [ -e /var/lib/rs-proof/second ]; then phase=verify; fi
fi

# No host-supplied data is used as file contents or an expected digest.
stage=challenge
stty -echo
printf '\nRS02 ready %s\n' "$phase"
IFS= read -t 45 -r challenge
[ "${#challenge}" = 12 ]
case "$challenge" in *[!a-f0-9]*) exit 1 ;; esac

if [ "$phase" = install ]; then . /guest-install.sh; fi
stage=mount
check_mount "${root:-/}"
stage=payload
dir=$root/var/lib/rs-proof
if [ "$phase" = install ]; then
    mkdir -p "$dir"
    new_payload "$dir/first"
fi
first=$(digest "$dir/first")
second=-
if [ "$phase" = mutate ]; then new_payload "$dir/second"; fi
if [ "$phase" != install ]; then second=$(digest "$dir/second"); fi

stage=flush
sync
if [ "$phase" = install ]; then
    umount /target
else
    mount -o remount,ro /dev/vda1 /
fi

# Wait for the host to consume the entire response before cutting serial power.
stage=shutdown
printf '\nRS02 proof %s %s %s %s %s\n' "$phase" "$challenge" "$boot_id" "$first" "$second"
IFS= read -t 45 -r ack
[ "$ack" = off ]
poweroff -f
