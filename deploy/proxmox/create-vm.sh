#!/bin/sh
# Create a small headless vault VM on a Proxmox VE host: an Ubuntu cloud image as the
# OS disk and one separately stored data disk. Run as root on the host.
#
# By default this prints the commands it would run. Pass --apply to run them.
# Every site-specific value (VM id, storages, sizes, bridge, key) is a flag; nothing
# about a particular network or machine is assumed.
#
# The data disk is attached with backup=0. A model vault on a guest disk is not a
# backup of anything, and a VM snapshot or second virtual disk on the same physical
# device is not an independent copy. See docs/headless-linux.md.
set -eu

usage() {
	cat <<'EOF'
usage: create-vm.sh --vmid ID --cloud-image FILE --os-storage STORAGE --data-storage STORAGE
                    --data-size-gib N --ssh-key-file FILE [options] [--apply]

  --vmid ID                 new VM id (refused if it exists)
  --name NAME               VM name (default modelprepper-vault)
  --cloud-image FILE        Ubuntu cloud image on the host, e.g. noble or resolute server cloudimg
  --os-storage STORAGE      storage for the OS disk and cloud-init drive
  --os-size-gib N           OS disk size (default 40)
  --data-storage STORAGE    storage for the data disk (put it on the bulk device)
  --data-size-gib N         data disk size
  --data-format FMT         data disk format on file storage, e.g. qcow2 (default: storage default)
  --cores N                 vCPUs (default 2)
  --memory-mib N            memory (default 4096; building from source needs about 4 GiB)
  --balloon-mib N           balloon floor (default: half of memory)
  --cpuunits N              CPU weight; lower is lower priority (default 100)
  --bridge BRIDGE           network bridge (default vmbr0)
  --ip CIDR --gateway IP    static address (default DHCP)
  --user NAME               cloud-init admin user (default modelprepper-admin)
  --ssh-key-file FILE       public key for that user
  --vendor-snippet VOLID    cloud-init vendor data, e.g. local:snippets/modelprepper-vendor.yaml
                            (see vendor-data.yaml beside this script)
  --exclude-from-backup JOB add the VM id to this "all" vzdump job's exclude list
  --apply                   run the commands instead of printing them
EOF
}

die() {
	printf 'create-vm: %s\n' "$*" >&2
	exit 1
}

vmid='' name=modelprepper-vault cloud_image='' os_storage='' os_size=40
data_storage='' data_size='' data_format='' cores=2 memory=4096 balloon='' cpuunits=100
bridge=vmbr0 ip='' gateway='' user=modelprepper-admin ssh_key='' vendor='' backup_job='' apply=0

while [ $# -gt 0 ]; do
	case "$1" in
	--vmid) vmid=${2:?}; shift 2 ;;
	--name) name=${2:?}; shift 2 ;;
	--cloud-image) cloud_image=${2:?}; shift 2 ;;
	--os-storage) os_storage=${2:?}; shift 2 ;;
	--os-size-gib) os_size=${2:?}; shift 2 ;;
	--data-storage) data_storage=${2:?}; shift 2 ;;
	--data-size-gib) data_size=${2:?}; shift 2 ;;
	--data-format) data_format=${2:?}; shift 2 ;;
	--cores) cores=${2:?}; shift 2 ;;
	--memory-mib) memory=${2:?}; shift 2 ;;
	--balloon-mib) balloon=${2:?}; shift 2 ;;
	--cpuunits) cpuunits=${2:?}; shift 2 ;;
	--bridge) bridge=${2:?}; shift 2 ;;
	--ip) ip=${2:?}; shift 2 ;;
	--gateway) gateway=${2:?}; shift 2 ;;
	--user) user=${2:?}; shift 2 ;;
	--ssh-key-file) ssh_key=${2:?}; shift 2 ;;
	--vendor-snippet) vendor=${2:?}; shift 2 ;;
	--exclude-from-backup) backup_job=${2:?}; shift 2 ;;
	--apply) apply=1; shift ;;
	-h | --help) usage; exit 0 ;;
	*) usage >&2; die "unknown argument: $1" ;;
	esac
done

for required in vmid cloud_image os_storage data_storage data_size ssh_key; do
	eval "value=\${$required}"
	# shellcheck disable=SC2154 # assigned by eval above
	[ -n "$value" ] || { usage >&2; die "missing --$(printf %s "$required" | tr _ -)"; }
done
for number in "$vmid" "$os_size" "$data_size" "$cores" "$memory" "$cpuunits" ${balloon:+"$balloon"}; do
	case "$number" in '' | *[!0-9]*) die "not a whole number: $number" ;; esac
done
[ -n "$balloon" ] || balloon=$((memory / 2))
case "$balloon" in '' | *[!0-9]*) die "not a whole number: $balloon" ;; esac
valid_ident() {
	case "$1" in
	'' | *[!A-Za-z0-9._-]*) return 1 ;;
	.. | .) return 1 ;;
	*) return 0 ;;
	esac
}
valid_ident "$name" || die "invalid --name: $name"
valid_ident "$os_storage" || die "invalid --os-storage: $os_storage"
valid_ident "$data_storage" || die "invalid --data-storage: $data_storage"
valid_ident "$bridge" || die "invalid --bridge: $bridge"
valid_ident "$user" || die "invalid --user: $user"
[ -z "$data_format" ] || valid_ident "$data_format" || die "invalid --data-format: $data_format"
[ -z "$backup_job" ] || valid_ident "$backup_job" || die "invalid --exclude-from-backup: $backup_job"
lf=$(printf '\n_')
lf=${lf%_}
cr=$(printf '\r')
for no_comma in "$cloud_image" "$ip" "$gateway" "$vendor"; do
	case "$no_comma" in
	*,* | *"$lf"* | *"$cr"*) die "argument cannot contain commas or newlines: $no_comma" ;;
	esac
done
[ -z "$ip" ] || [ -n "$gateway" ] || die "--ip needs --gateway"
[ -f "$cloud_image" ] || die "no cloud image at $cloud_image"
[ -f "$ssh_key" ] || die "no public key at $ssh_key"
command -v qm >/dev/null 2>&1 || die "qm not found; run this on a Proxmox VE host"
if qm status "$vmid" >/dev/null 2>&1; then die "VM $vmid already exists"; fi
pvesm status --storage "$os_storage" >/dev/null || die "unknown storage $os_storage"
pvesm status --storage "$data_storage" >/dev/null || die "unknown storage $data_storage"

if [ -n "$ip" ]; then ipconfig="ip=$ip,gw=$gateway"; else ipconfig="ip=dhcp"; fi
data_opts="discard=on,iothread=1,backup=0"
[ -z "$data_format" ] || data_opts="format=$data_format,$data_opts"

run() {
	if [ "$apply" -eq 1 ]; then
		printf '+ %s\n' "$*"
		"$@"
	else
		printf '%s\n' "$*"
	fi
}

[ "$apply" -eq 1 ] || printf '# dry run; pass --apply to execute\n'
if [ -n "$backup_job" ]; then
	raw_job=$(pvesh get "/cluster/backup/$backup_job" --output-format json) || die "failed to read cluster backup job $backup_job"
	current=$(printf '%s\n' "$raw_job" | sed -n 's/.*"exclude"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')
	case ",$current," in
	*",$vmid,"*) ;;
	*) run pvesh set "/cluster/backup/$backup_job" --exclude "${current:+$current,}$vmid" ;;
	esac
fi
run qm create "$vmid" --name "$name" --ostype l26 --cpu host --cores "$cores" --cpuunits "$cpuunits" \
	--memory "$memory" --balloon "$balloon" --agent enabled=1 --scsihw virtio-scsi-single \
	--net0 "virtio,bridge=$bridge" --serial0 socket --vga serial0 --onboot 1 --tags modelprepper
run qm set "$vmid" --scsi0 "$os_storage:0,import-from=$cloud_image,discard=on,iothread=1,ssd=1" --boot order=scsi0
run qm resize "$vmid" scsi0 "${os_size}G"
run qm set "$vmid" --scsi1 "$data_storage:$data_size,$data_opts"
run qm set "$vmid" --ide2 "$os_storage:cloudinit" --ciuser "$user" --sshkeys "$ssh_key" --ipconfig0 "$ipconfig"
[ -z "$vendor" ] || run qm set "$vmid" --cicustom "vendor=$vendor"
run qm start "$vmid"
cat <<EOF
# Next: once the guest is up, copy deploy/linux/prepare-guest.sh to it and run
#   sudo sh prepare-guest.sh --data-device /dev/disk/by-id/<data disk> --format
# Watch host free space on $data_storage as well as guest df: thin disks can outgrow the device.
EOF
