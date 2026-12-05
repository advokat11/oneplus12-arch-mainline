#!/system/bin/sh
# Android-side: run a command inside /data/local/tmp/arch with /dev,/proc,/sys bound.
R=/data/local/tmp/arch
BB=/data/local/tmp/busybox
grep -q " $R " /proc/mounts || mount -t ext4 /dev/block/sda15 $R || exit 1
for d in dev dev/pts proc sys; do
	grep -q " $R/$d " /proc/mounts && continue
	case $d in
		proc) mount -t proc proc $R/proc ;;
		sys) mount -t sysfs sysfs $R/sys ;;
		dev/pts) mount -t devpts devpts $R/dev/pts ;;
		*) mount --bind /$d $R/$d ;;
	esac
done
mkdir -p $R/tmp && chmod 1777 $R/tmp
env -i HOME=/root TERM=xterm PATH=/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin \
	$BB chroot $R "$@"
rc=$?
for d in dev/pts dev proc sys; do umount $R/$d 2>/dev/null || umount -l $R/$d; done
exit $rc
