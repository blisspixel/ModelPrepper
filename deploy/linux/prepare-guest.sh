#!/bin/sh
# Prepare a Linux guest for the headless vault profile in docs/headless-linux.md.
#
# Run as root on the guest. The script is idempotent and changes only:
#   - the data filesystem (formatted only with --format, and only when blank)
#   - one UUID line in /etc/fstab for the data mountpoint
#   - the bare mountpoint (root-owned, immutable while unmounted)
#   - a system account and its state directory
#   - the vault, stage and incoming directories on the mounted data disk
#   - /usr/local/bin/modelprepper when --binary is given
#   - the system service and timer when --units is given (the timer is never enabled)
#
# It does not initialize a vault, write a config, enable a timer, or download anything.
set -eu

usage() {
	cat <<'EOF'
usage: prepare-guest.sh --data-device DEVICE [options]

  --data-device DEVICE   whole data disk, for example /dev/disk/by-id/scsi-...  (required)
  --format               create ext4 on DEVICE; refused if DEVICE has any signature
  --mountpoint PATH      data mountpoint (default /srv/model-data)
  --account NAME         unprivileged vault account (default modelprepper)
  --state PATH           config and catalog directory (default /var/lib/modelprepper)
  --intake-owner USER    let USER write incoming/ and the vault account read it (default: vault account)
  --binary PATH          install this executable as /usr/local/bin/modelprepper
  --units DIR            install DIR/modelprepper-vault.{service,timer} with the data UUID filled in
  -h, --help             show this help
EOF
}

die() {
	printf 'prepare-guest: %s\n' "$*" >&2
	exit 1
}

data_device=
format=0
mountpoint=/srv/model-data
account=modelprepper
state=/var/lib/modelprepper
intake_owner=
binary=
units=

while [ $# -gt 0 ]; do
	case "$1" in
	--data-device) data_device=${2:?}; shift 2 ;;
	--format) format=1; shift ;;
	--mountpoint) mountpoint=${2:?}; shift 2 ;;
	--account) account=${2:?}; shift 2 ;;
	--state) state=${2:?}; shift 2 ;;
	--intake-owner) intake_owner=${2:?}; shift 2 ;;
	--binary) binary=${2:?}; shift 2 ;;
	--units) units=${2:?}; shift 2 ;;
	-h | --help) usage; exit 0 ;;
	*) usage >&2; die "unknown argument: $1" ;;
	esac
done

[ -n "$data_device" ] || { usage >&2; die "--data-device is required"; }
[ "$(id -u)" -eq 0 ] || die "run as root"
[ "$(uname -s)" = Linux ] || die "Linux only"
for tool in blkid findmnt lsblk mount useradd install chattr; do
	command -v "$tool" >/dev/null 2>&1 || die "missing $tool"
done
case "$mountpoint" in /?*) ;; *) die "--mountpoint must be absolute" ;; esac
case "$state" in /?*) ;; *) die "--state must be absolute" ;; esac
while [ "$mountpoint" != / ] && [ "${mountpoint%/}" != "$mountpoint" ]; do mountpoint=${mountpoint%/}; done
while [ "$state" != / ] && [ "${state%/}" != "$state" ]; do state=${state%/}; done
for safe_path in "$mountpoint" "$state"; do
	case "$safe_path" in
	*[[:space:]\\]* | */./* | */../* | */. | */..) die "unsafe directory path: $safe_path" ;;
	esac
done
valid_username() {
	printf '%s\n' "$1" | LC_ALL=C grep -Eq '^[a-z_][a-z0-9_-]{0,31}$'
}
valid_username "$account" || die "invalid --account username: $account"
[ "$account" != root ] || die "--account cannot be root"
if [ -n "$intake_owner" ]; then
	valid_username "$intake_owner" || die "invalid --intake-owner username: $intake_owner"
	[ "$intake_owner" != root ] || die "--intake-owner cannot be root"
fi
if id -- "$account" >/dev/null 2>&1; then
	[ "$(id -u -- "$account")" -ne 0 ] || die "--account cannot resolve to UID 0"
fi
if [ -n "$intake_owner" ]; then
	id -- "$intake_owner" >/dev/null 2>&1 || die "no such user: $intake_owner"
	[ "$(id -u -- "$intake_owner")" -ne 0 ] || die "--intake-owner cannot resolve to UID 0"
fi
check_no_symlinks() {
	p=$1
	while [ "$p" != / ] && [ -n "$p" ]; do
		[ ! -L "$p" ] || die "$1 cannot be or traverse a symlink ($p)"
		p=$(dirname -- "$p")
	done
}
check_no_symlinks "$mountpoint"
check_no_symlinks "$state"

device=$(readlink -f -- "$data_device")
[ -b "$device" ] || die "$data_device is not a block device"
[ "$(lsblk -dno TYPE -- "$device")" = disk ] || die "$data_device is not a whole disk"
if findmnt -rn -S "$device" >/dev/null 2>&1 || [ "$(lsblk -no MOUNTPOINTS -- "$device" | tr -d '[:space:]')" != "" ]; then
	mounted_on=$(findmnt -rn -S "$device" -o TARGET || true)
	[ "$mounted_on" = "$mountpoint" ] || die "$device is in use (mounted at '${mounted_on:-a partition}')"
fi

fstype=$(blkid -p -s TYPE -o value -- "$device" 2>/dev/null || true)
if [ "$format" -eq 1 ] && [ -z "$fstype" ]; then
	[ "$(lsblk -no NAME -- "$device" | wc -l)" -eq 1 ] || die "$device has partitions; refusing to format"
	[ -z "$(blkid -p -o value -- "$device" 2>/dev/null || true)" ] || die "$device has a signature; refusing to format"
	# One inode per MiB is ample for model bundles and keeps fsck fast on a large disk.
	mkfs.ext4 -q -L model-data -m 1 -T largefile -- "$device"
	fstype=ext4
fi
case "$fstype" in
ext4 | xfs | btrfs) ;;
'') die "$device has no filesystem; pass --format to create ext4" ;;
*) die "$device holds $fstype; ModelPrepper needs a local ext4, xfs or btrfs filesystem" ;;
esac
uuid=$(blkid -s UUID -o value -- "$device")
printf '%s\n' "$uuid" | LC_ALL=C grep -Eq '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$' ||
	die "unexpected filesystem UUID '$uuid' on $device"

# The bare mountpoint must never receive writes when the disk is absent.
if ! findmnt -rn --mountpoint "$mountpoint" >/dev/null 2>&1; then
	[ ! -L "$mountpoint" ] || die "$mountpoint cannot be a symlink"
	[ -d "$mountpoint" ] && chattr -i "$mountpoint"
	install -d -o root -g root -m 0755 "$mountpoint"
	[ -z "$(ls -A "$mountpoint")" ] || die "$mountpoint is not empty while unmounted"
	chattr +i "$mountpoint"
fi

fstab_line="UUID=$uuid $mountpoint $fstype defaults,nodev,nosuid,noexec,nofail,x-systemd.device-timeout=30s 0 2"
existing=$(awk -v m="$mountpoint" '$1 !~ /^#/ && $2 == m' /etc/fstab)
if [ -z "$existing" ]; then
	printf '%s\n' "$fstab_line" >>/etc/fstab
elif [ "$(printf '%s\n' "$existing" | awk '{print $1}')" != "UUID=$uuid" ]; then
	die "/etc/fstab already mounts $mountpoint from a different source: $existing"
fi
command -v systemctl >/dev/null 2>&1 && systemctl daemon-reload
findmnt -rn --mountpoint "$mountpoint" >/dev/null 2>&1 || mount "$mountpoint"
[ "$(findmnt -rn --mountpoint "$mountpoint" -o UUID)" = "$uuid" ] || die "$mountpoint is not the expected filesystem $uuid"
# Compare the open directory with the mount table in case a parent hides the data disk.
exec 9<"$mountpoint"
visible_id=$(awk '$1 == "mnt_id:" {print $2}' /proc/self/fdinfo/9)
exec 9<&-
if [ -z "$visible_id" ] || [ "$(findmnt -rn --mountpoint "$mountpoint" -o ID)" != "$visible_id" ]; then
	die "the data mount is hidden or ambiguous"
fi

if ! id -- "$account" >/dev/null 2>&1; then
	useradd --system --user-group --home-dir "$state" --no-create-home --shell /usr/sbin/nologin -- "$account"
fi
[ "$(id -u -- "$account")" -ne 0 ] || die "--account cannot resolve to UID 0"
[ ! -L "$state" ] || die "$state cannot be a symlink"
install -d -o "$account" -g "$account" -m 0700 -- "$state"
for sub in vault stage incoming; do
	[ ! -L "$mountpoint/$sub" ] || die "$mountpoint/$sub cannot be a symlink"
done
install -d -o "$account" -g "$account" -m 0700 -- "$mountpoint/vault"
install -d -o "$account" -g "$account" -m 0700 -- "$mountpoint/stage"
if [ -n "$intake_owner" ]; then
	id -- "$intake_owner" >/dev/null 2>&1 || die "no such user: $intake_owner"
	# setgid keeps new intake files in the vault account's group so adoption can read them.
	install -d -o "$intake_owner" -g "$account" -m 2750 -- "$mountpoint/incoming"
else
	install -d -o "$account" -g "$account" -m 0750 -- "$mountpoint/incoming"
fi

tmp_bin=''
tmp_unit=''
tmp_timer=''
cleanup_tmp() {
	[ -z "$tmp_bin" ] || rm -f -- "$tmp_bin"
	[ -z "$tmp_unit" ] || rm -f -- "$tmp_unit"
	[ -z "$tmp_timer" ] || rm -f -- "$tmp_timer"
}
trap cleanup_tmp EXIT

if [ -n "$binary" ]; then
	if [ -L "$binary" ] || [ ! -f "$binary" ]; then
		die "$binary must be a regular file"
	fi
	check_no_symlinks /usr/local/bin
	if [ -L /usr/local/bin/modelprepper ] || [ -d /usr/local/bin/modelprepper ]; then
		die "/usr/local/bin/modelprepper must not be a symlink or directory"
	fi
	tmp_bin=$(mktemp /usr/local/bin/.modelprepper.XXXXXX)
	install -o root -g root -m 0755 -- "$binary" "$tmp_bin"
	# shellcheck disable=SC2016 # $1 is intentionally evaluated inside the child sh from argv
	ver_out=$(su -s /bin/sh -- "$account" -c '"$1" --version' sh "$tmp_bin") || die "$binary failed version check"
	case "$ver_out" in modelprepper\ *) ;; *) die "unexpected binary version output: $ver_out" ;; esac
	mv -f -- "$tmp_bin" /usr/local/bin/modelprepper
	tmp_bin=''
fi

if [ -n "$units" ]; then
	if [ "$mountpoint" != /srv/model-data ] || [ "$account" != modelprepper ] || [ "$state" != /var/lib/modelprepper ]; then
		die "--units expects the default mountpoint, account and state paths used by the shipped units"
	fi
	check_no_symlinks /etc/systemd/system
	for unit_name in modelprepper-vault.service modelprepper-vault.timer; do
		if [ -L "$units/$unit_name" ] || [ ! -f "$units/$unit_name" ]; then
			die "$units/$unit_name must be a regular file"
		fi
		if [ -L "/etc/systemd/system/$unit_name" ] || [ -d "/etc/systemd/system/$unit_name" ]; then
			die "/etc/systemd/system/$unit_name must not be a symlink or directory"
		fi
	done
	tmp_unit=$(mktemp /etc/systemd/system/.modelprepper-vault.service.XXXXXX)
	sed "s/REPLACE_WITH_DATA_UUID/$uuid/g" -- "$units/modelprepper-vault.service" >"$tmp_unit"
	chmod 0644 -- "$tmp_unit"
	mv -f -- "$tmp_unit" /etc/systemd/system/modelprepper-vault.service
	tmp_unit=''
	tmp_timer=$(mktemp /etc/systemd/system/.modelprepper-vault.timer.XXXXXX)
	install -m 0644 -- "$units/modelprepper-vault.timer" "$tmp_timer"
	mv -f -- "$tmp_timer" /etc/systemd/system/modelprepper-vault.timer
	tmp_timer=''
	systemctl daemon-reload
	systemd-analyze verify --generators=yes /etc/systemd/system/modelprepper-vault.service /etc/systemd/system/modelprepper-vault.timer
fi

cat <<EOF
data filesystem: $device ($fstype) UUID=$uuid mounted at $mountpoint
account: $account   state: $state
Record the UUID with your configuration backup. Next, as $account:
  modelprepper config init --output $state/config.toml --catalog $state/catalog --volume $mountpoint/vault
  (set storage limits in the config)
  modelprepper config check --config $state/config.toml
  modelprepper init --config $state/config.toml
  modelprepper settings --config $state/config.toml set downloads-folder $mountpoint/stage
The timer is installed only with --units and is never enabled by this script.
EOF
