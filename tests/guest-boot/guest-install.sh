# Only sourced by guest-proof.sh in the live Alpine environment.
check_blank_target() {
    grep -qw riverswarm_install=1 /proc/cmdline
    [ -b /dev/sr0 ] && [ -b /dev/vda ] && [ ! -e /dev/vda1 ] || return 1
    [ "$(cat /sys/class/block/vda/size)" = 2097152 ]
    dd if=/dev/zero of=/tmp/zero bs=1M count=1
    dd if=/dev/vda of=/tmp/head bs=1M count=1
    cmp /tmp/zero /tmp/head
}

install_partition() {
    printf 'label: dos\n\nstart=2048, type=83, bootable\n' | sfdisk /dev/vda
    [ -b /dev/vda1 ]
    # Keep this disposable BIOS test filesystem readable by Syslinux 6.
    mkfs.ext4 -F -O ^64bit,^metadata_csum_seed,^metadata_csum,^orphan_file /dev/vda1
    mkdir -p /target
    mount -t ext4 /dev/vda1 /target
}

install_userspace() {
    set -- /media/*/apks/x86_64/APKINDEX.tar.gz
    [ "$#" = 1 ] && [ -f "$1" ] || return 1
    repo=${1%/x86_64/*}
    mkdir -p /target/etc/apk
    cp -a /etc/apk/keys /target/etc/apk/
    apk add --initdb --no-network --root /target --repository "$repo" alpine-base
    [ -x /target/sbin/init ]
    [ "$(cat /target/etc/alpine-release)" = 3.22.8 ]
    cp /guest-proof.sh /target/
    printf '::sysinit:/bin/sh /guest-proof.sh\n' > /target/etc/inittab
    printf '/dev/vda1 / ext4 defaults 0 1\n' > /target/etc/fstab
}

install_bootloader() {
    mkdir -p /target/boot
    # The disk uses the unmodified Alpine kernel and initramfs from the ISO.
    cp "$repo"/../boot/vmlinuz-virt "$repo"/../boot/initramfs-virt /target/boot/
    chmod 755 /sbin/extlinux
    /sbin/extlinux --install /target/boot
    [ -s /target/boot/ldlinux.c32 ] || cp /usr/share/syslinux/ldlinux.c32 /target/boot/
    dd if=/usr/share/syslinux/mbr.bin of=/dev/vda conv=notrunc
    cat > /target/boot/extlinux.conf <<'CONFIG'
SERIAL 0 115200
DEFAULT alpine
PROMPT 0
TIMEOUT 1
LABEL alpine
  LINUX /boot/vmlinuz-virt
  INITRD /boot/initramfs-virt
  APPEND root=/dev/vda1 rootfstype=ext4 rootflags=rw modules=virtio_blk,ext4 console=ttyS0,115200 quiet
CONFIG
}

stage=blank
printf '\nRS02 step blank\n'
check_blank_target
stage=partition
printf '\nRS02 step partition\n'
install_partition
stage=packages
printf '\nRS02 step packages\n'
install_userspace
stage=bootloader
printf '\nRS02 step bootloader\n'
install_bootloader
