# A headless Linux vault

Use this profile for an Ubuntu or Arch guest with a small system disk and a separately attached bulk disk. The first usable workflow is supervised intake. The same native CLI works without a torrent client, inference server, GPU or desktop. The [installation guide](installation.md) covers building the experimental executable. Record its Git revision with your configuration backup.

## Optional provisioning helpers

Two POSIX shell scripts automate the layout below. They hold no site-specific values; every VM id, storage name, size, bridge and key is a flag.

- [deploy/proxmox/create-vm.sh](../deploy/proxmox/create-vm.sh) runs on a Proxmox VE host. It creates a VM from an Ubuntu cloud image with an OS disk and one data disk on a storage you name, attaches the data disk with `backup=0`, and can exclude the VM from an "all VMs" backup job. It prints the commands unless given `--apply`. [vendor-data.yaml](../deploy/proxmox/vendor-data.yaml) is an example cloud-init snippet that installs the guest agent and build tools.
- [deploy/linux/prepare-guest.sh](../deploy/linux/prepare-guest.sh) runs as root on the guest. It formats the data disk only with `--format` and only when the disk carries no signature, mounts it by UUID with `nofail`, makes the bare mountpoint immutable, creates the `modelprepper` account and the directories in the table below, and optionally installs a built executable and the service units with the UUID filled in. It never writes a config, initializes a vault or enables the timer.

These helpers produce a configured guest, not qualification evidence. The drills below still need to be run and recorded.

## Place the files

| Example path | Writer | What to keep there |
| --- | --- | --- |
| `/var/lib/modelprepper/config.toml`, `/var/lib/modelprepper/catalog` | Vault operator | Config and local SQLite catalog on the system disk |
| `/srv/model-data/stage` | Vault operator only | Checkpoints and partial downloads beside the vault on the mounted data disk. Leave room for staging and publication. |
| `/srv/model-data/vault` | Vault operator only | Empty directory on the attached data filesystem for the primary volume |
| `/srv/model-data/incoming` | Intake account | External client's partial and completed files. Give the vault operator read access to completed files. |
| Separately mounted backup medium | Backup operator or vault writer during replication | Verified bundles, retained configuration and consistent catalog backup |

Mount the data filesystem by its recorded UUID. The administrator owns the underlying empty mountpoint and leaves it unwritable by either service identity. Create the writable child directories **on the mounted disk**. Before first initialization or starting an external client, check the exact mountpoint and expected filesystem UUID. A directory on the OS filesystem can exist at the same pathname after a mount failure. For example, in a shell with the expected UUID recorded independently:

```sh
test -n "$EXPECTED_DATA_UUID" &&
  test "$(findmnt -rn --mountpoint /srv/model-data -o UUID)" = "$EXPECTED_DATA_UUID" ||
  exit 1
findmnt --mountpoint /srv/model-data -o TARGET,SOURCE,FSTYPE,OPTIONS
df -B1 /var/lib/modelprepper /srv/model-data
```

Run these commands as the unprivileged vault operator after the mount check and directory setup. `config init` creates a new file.

```sh
cfg=/var/lib/modelprepper/config.toml
modelprepper config init --output "$cfg" --catalog /var/lib/modelprepper/catalog --volume /srv/model-data/vault
```

Before running `init`, set the measured storage limits in the config. To manage a second disk, verify its mount UUID as above and add its empty vault directory to the same config. For example:

```toml
[[volumes]]
label = "backup"
path = "/srv/model-backup/vault"
```

```sh
modelprepper config check --config "$cfg"
modelprepper init --config "$cfg"
modelprepper status --config "$cfg" --json
```

Record the vault and volume IDs separately from the filesystem UUID. On reboot, compare both layers of identity before intake. An offline, missing-marker or mismatched volume needs investigation. Keep the client stopped until the expected mount returns. Keep management private. Give the intake process access only to incoming files, and give consumers a read-only mount of the published files. Keep catalog, checkpoints, credentials, writable vault paths, host mounts and management sockets out of both. The CLI may need its writer lock even for inspection. A consumer can read the files directly.

### Bind an external client to the data disk

If a packaged torrent client runs as a systemd system service, the administrator can add these settings to its existing service drop-in. Set both the client's incomplete and completed download locations under `/srv/model-data/incoming`. Keep its private settings in its own service state directory. The example assumes a UUID-backed mount configured at `/srv/model-data`. Substitute the actual UUID before use and use `systemd-escape --path --suffix=mount` to obtain the unit name if the mountpoint changes.

```ini
[Unit]
BindsTo=srv-model\x2ddata.mount
After=srv-model\x2ddata.mount
ConditionPathIsMountPoint=/srv/model-data

[Service]
ExecCondition=/usr/bin/findmnt --noheadings --output TARGET --mountpoint /srv/model-data --source UUID=REPLACE_WITH_DATA_UUID
InaccessiblePaths=-/var/lib/modelprepper -/srv/model-data/vault -/srv/model-backup
```

The binding stops the service when the mount unit becomes inactive. The condition checks the source again before the client starts. Inspect the resulting unit with `systemctl cat` and verify it with `systemd-analyze verify` on the guest. Keep the client stopped while choosing its private management and peer settings. [systemd unit dependencies](https://www.freedesktop.org/software/systemd/man/latest/systemd.unit.html) | [Service start conditions](https://www.freedesktop.org/software/systemd/man/latest/systemd.service.html) | [findmnt source and mountpoint selection](https://man7.org/linux/man-pages/man8/findmnt.8.html)

## Prepared system service profile

The repository includes a reviewable [system service](../deploy/systemd/modelprepper-vault.service) and [daily timer](../deploy/systemd/modelprepper-vault.timer) for the paths above. They are preparation artifacts; this work installs no VM service. The system service runs one `watch` pass as the dedicated `modelprepper` account, writes only the catalog/stage and vault paths, uses the journal, and has a twelve-hour execution timeout without automatic restart. It requires the data mount and checks its expected UUID before launching. Unlike a skipped condition, a failed pre-start UUID check fails the service. ModelPrepper still checks its own volume markers. See [systemd execution settings](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html) and [mount dependencies](https://www.freedesktop.org/software/systemd/man/latest/systemd.unit.html).

On a machine with a small system disk, the sample service keeps partial downloads on the data disk. Create the private `stage` directory only after verifying the mount. Match manual commands to the service with `modelprepper settings --config /var/lib/modelprepper/config.toml set downloads-folder /srv/model-data/stage`. Compare `schedule preview` with the service arguments and check both paths in `ReadWritePaths`. The system service supplies its own explicit `--stage`, which takes precedence. If upgrading, stop writers and finish or account for any partial transfers in the old directory first. A path change does not migrate them.

When the VM is ready, the administrator must create the unprivileged account and intended directories, install the reviewed native executable at `/usr/local/bin/modelprepper`, substitute the recorded filesystem UUID, and review storage limits and watches. Initialize the vault explicitly as that account after the mount check. The template does not initialize a missing disk. Add any separately approved extra volume to both configuration and writable service paths. Do not run this system timer alongside the per-user timer from `schedule install`.

Before installing, run `cargo xtask check-units --binary <linux-binary>`. It verifies temporary copies with `systemd-analyze verify`, installs nothing, and starts nothing. On the actual guest, inspect the edited units, verify again, run one supervised pass, inspect `systemctl status modelprepper-vault.service` and `journalctl -u modelprepper-vault.service`, then explicitly enable the timer only after the mount/restart drill passes. A failed source or transfer now makes `watch` exit nonzero and keeps its per-source report. Proposals and budget pauses remain normal results. Timer activation does not create approvals, discover candidates or qualify unattended admission.

### Check a system watch when the disk is missing

Use the UUID recorded during installation. Reading it back from an untrusted replacement would defeat the comparison. This command reads host evidence without opening the vault or starting a service.

```sh
modelprepper schedule system-health --data-uuid "$expected_uuid" --json
```

1. Check `storage` first. If it reports `missing`, `wrong_uuid` or `unverified`, restore the correct mount. Do not initialize a replacement at the bare mountpoint. A UUID match alone cannot distinguish a cloned filesystem.
2. Compare `last_trigger` and `next_trigger` with `last_attempt_utc` and `last_success_utc`. A timer can fire while a failed mount guard prevents a new watch. A previous success can predate the latest trigger. The next trigger is a scheduled time, with no promise of an automatic retry.
3. Check `last_outcome`. A start without a matching outcome may mean interruption or incomplete logs. An empty watch list cannot record success. A successful watch pass can include budget pauses or proposals. Verify the saved bytes separately.
4. If timestamps are unknown, check journal access and retention. The updated service template adds `--journal-events` and `--require-data-uuid` to `watch`. Replace both UUID placeholders. The open directory must match the mount ID as well as the expected filesystem UUID. Existing units need a reviewed update after installing the corresponding CLI. Old logs cannot supply missing markers. Never enable the timer just to populate these fields.

The CLI queries the prepared system unit, independently of the per-user `schedule status`. A successful inspection means the mount matches and the timer state is active or disabled. Inspect the individual observations before relying on a check. The command makes no changes and issues no transfer grant.

## Optional container package

The [development Dockerfile](../deploy/container/Dockerfile) builds the same locked native executable and puts it in a small Debian runtime with the project license. Rust exists only in the build stage; no Python, Node, torrent client, database server or inference runtime is installed in the final image. Docker is optional. No image is published and no multi-architecture container qualification is claimed. Builder and runtime images are pinned by digest. Review base updates explicitly and record the final image digest with validation evidence. Published images will need dependency notices and provenance under the release gate.

Build from the repository root on a Linux Docker Engine:

```sh
docker build --file deploy/container/Dockerfile --tag modelprepper-local .
cargo xtask test-container --image modelprepper-local
```

The fixture uses tiny synthetic bytes, fresh temporary bind mounts, no network, a read-only root filesystem, no capabilities and the invoking user's UID/GID. Every CLI process is a new container. It exercises baseline import, replica, catalog backup and backup-only rebuild without the original state or primary mounted, then refuses a changed marker. Its directories share one underlying host filesystem. This is packaging/restart evidence, not an independent-media or offline-inference drill.

For an operator command, bind the local catalog/stage filesystem at a fixed container path such as `/state`, and the identified data filesystem at a fixed path such as `/data`. Supply an explicit `--user <uid>:<gid>`, `--read-only`, `--cap-drop=ALL` and `--security-opt=no-new-privileges`. Use `--mount type=bind` with pre-existing source directories; do not create a missing disk path as a container side effect. Mount completed intake read-only and expose published copies read-only to consumers. Preserve container paths across restarts because the catalog binds configured absolute paths. Keep state off the image layer. Unsupported overlay or Desktop-shared filesystems remain refused. Container packaging does not broaden the filesystem policy. The host's mount UUID and non-writable bare mountpoint checks still apply before launch. Do not mount the Docker socket or make the container privileged.

## Review new publisher activity

These commands require a source build newer than the v0.28.0 preview. Start with a private directory of [named author scans](contracts.md#refresh-publisher-scans) and keep the previous observations. Choose a new destination for each pass. Replace the paths in this example with your own.

```text
modelprepper discovery-refresh --baseline scans/week-01 --monitor
modelprepper discovery-refresh --baseline scans/week-01 --monitor --config config.toml --check --output scans/week-02 --fail-on-change --json
modelprepper discovery-monitor --scan-dir scans/week-01 --scan-dir scans/week-02/scans --json
modelprepper discovery-inbox --config config.toml --scan-dir scans/week-02/scans --pipeline-tag text-generation --untagged --unrecorded --json
```

Only the second command contacts the publisher. Check its [completion and alert fields](contracts.md#monitor-a-refresh-in-one-pass) before running the two offline commands. Keep the dated scans, complete resolution reports and access observations together. The monitor can be replayed even when the vault is unavailable.

For a narrower report, run these commands after a successful refresh. The monitor returns a nonzero status for any change on a repository with a catalog record. The inbox selects unrecorded pins on those familiar repositories with consistent public flags. Both checks use the existing catalog offline.

```text
modelprepper discovery-monitor --scan-dir scans/week-01 --scan-dir scans/week-02/scans --config config.toml --fail-on-recorded-change --json
modelprepper discovery-inbox --config config.toml --scan-dir scans/week-02/scans --known-repos --reviewable --json
```

For new restrictions across all scanned publishers, use `--fail-on-restriction` alone on the monitor. A first sighting of an already gated model does not trigger that alert.

| Event | What to do |
| --- | --- |
| First sighting or return | Check for a usable commit, a previous review and the intended file selection. A task label alone cannot establish suitability. |
| Changed commit | Compare [pinned inventories](contracts.md#compare-pinned-inventories) before budgeting another copy. An edit to a model card can leave all weight identities unchanged and still warrant a terms review. |
| Gap or access change | Check the earlier pin independently. A page cap can hide a repository. For a moved file, [check recovery evidence](recovery-evidence.md) against the exact replacement path. |
| Conflicting observations | Keep both observations. Inspect the disagreement before using either commit. |

This workflow installs no service, edits no watch and grants no download permission. A filtered inbox can omit an already reviewed pin, including a rejected one. Remove the filters to inspect the full catalog comparison.

## Budget the copy on both sides of the VM

Record free bytes on the system, data and backup filesystems before intake, at peak staging, after publication, and after any separately authorized cleanup. Use the host storage administrator's measurement of backing-pool free capacity, thin provisioning and snapshot growth alongside the guest's `df`. Two guest disks sharing a physical HDD share its failure domain.

For example, a completed 100 GB intake and a new 100 GB copy need room for both while they coexist. If the intake already occupies the data drive, its bytes are already reflected in current free space. Include any other partials, transfer caches, replicas on the same pool, filesystem overhead, and the operator's free reserve. The nominal 10 TB of a virtual disk alone gives no safe admission limit. `workspace_bytes` remains unknown. Measure copy and verification times on the actual spindle before setting a schedule.

## Hand off completed files

1. For public Hugging Face artifacts supported by the current profile, save the source evidence using `modelprepper propose --config "$cfg" --repo "$repo" --revision "$commit" --json`. Use the full `plan_id` from the result. A changed commit needs its own review.
2. Manual media or an optional external client may supply bytes. PirateFace is the torrent locator discussed in the [source catalog](model-sources.md#pirateface-findings). Review redistribution rights and the client's upload, stop and peer-discovery settings **before joining a swarm**. Peers can see the client IP and pieces may upload during download. Leave peer networking off where rights or upload scope are unresolved. Keep private artifacts, credentials and signed access URLs out of peer intake.
3. Quiesce the completed directory. Keep the exact paths, required shards, selected representation, license and notices together. Run the following against the saved review. A mismatched path, hash, required shard or incomplete source is a reason to stop. Only the matched set is adopted.

```sh
modelprepper verify-local --config "$cfg" --plan "$plan" --path "$completed" &&
  modelprepper adopt --config "$cfg" --plan "$plan" --path "$completed" --copy
```

Keep the source and the receipt. This records `upstream-verified (local source)`. Local adoption keeps its custody manifest and saved review in the catalog. While the catalog and adopted files are available, run `modelprepper replica --config "$cfg" --plan "$plan" --volume "$backup_label"` to create a portable backup. Choose a second volume that was configured and initialized with the vault. The backup retains the publisher hashes and local-source provenance. For intake with no supported upstream proof, explicitly review the folder and use `import --config ... --repo ... --revision ... --volume ... --path ...`. Its 40-hex revision is an operator label. It records `local-baseline`, including when the same bytes have been seen elsewhere. A peer infohash cannot establish the publisher identity.

## Check a backup while the primary is offline

Run `modelprepper status --config "$cfg" --json` to find the full `plan_id` and recorded `volume_label` in `replicas`. With the original catalog and the backup mounted, run:

```sh
modelprepper verify-sealed --config "$cfg" --plan "$plan" --volume "$backup_label" --json
```

A successful result names the selected volume, reports `copy_kind: "replica"`, and sets `matched` to true after hashing the recorded files. A missing marker, unrecorded replica or conflicting bundle needs investigation. Omitting `--volume` checks the custody copy. After a fresh-catalog rebuild, the backup may itself be the custody volume.

## Recover before depending on the archive

Keep configuration, the catalog and payload from the same quiescent period. Save the private catalog snapshot to a new file on a supported local filesystem, outside the catalog and volume trees. For the layout above, a private sibling of the backup vault on the verified backup mount works. Set `snapshot` to a fresh filename each time.

```sh
modelprepper catalog-backup --config "$cfg" --output "$snapshot" --json
```

Retain the returned SHA-256, vault ID and executable revision with the backup inventory. The command includes committed WAL data, checks the SQLite snapshot and closes it as a standalone file before publication. The snapshot contains saved reviews and any historical grants. Limit access to the operator. Keep the config and model payloads separately. To recover that exact catalog on a clean offline guest, verify the retained checksum, keep scheduling disabled, and place the snapshot as `catalog.sqlite3` in a fresh private catalog directory. Create an empty `writer.lock` there. Reuse the config with its original volume labels and paths and run `status --json` to inspect identity and availability. The bundle-only rebuild below creates a new catalog with zero recovered grants. A VM snapshot shares the backing storage's failure modes.

For an existing seal or an imported baseline, run `replica --config ... --plan ... --volume ...` against the separately identified medium. Rehearse recovery on a fresh catalog path using retained configuration, original volume markers and bundles. Keep the original catalog unavailable and publisher access disabled. Run `rebuild --config ...`, inspect damaged, conflicting and offline entries, then `verify-sealed --config ... --plan ...` for the recovered custody copy. For a replica-only rehearsal, use a separate config with a fresh catalog path. List only the available backup volume, keep its original label, and make that label the default. Fresh-catalog recovery needs a valid marker for every volume listed in that config. If the command reports a missing or mismatched marker, reconnect the correct medium and retry with the same config. An older failed attempt may have left a schema-0 database. Preserve it and point the recovery config at a new empty catalog directory. A partial rebuild exits nonzero and returns its report. Use `unconfirmed_copies` to look up existing records and `unbundled_directories` to locate revision trees lacking their recovery document. A plain local adoption can have this shape. Keep its original catalog and create a verified replica while the adopted files and review are available. With only the backup, compare the recovered plans to your separately retained inventory. Record which medium supplied the verified bytes. Rebuild does not recreate grants. Retain the consistent catalog backup for reviews, adoptions without replicas, and other catalog records. Follow the [offline task drill](validation-drills.md#offline-task-and-restore) for actual runtime evidence.

| Failure to rehearse | Repository evidence | What the operator must observe on the real deployment |
| --- | --- | --- |
| Removed or replaced data disk | Tiny volume-identity and watch fixtures | Boot with data disk unavailable. Check the bare OS mountpoint for new files and the intake client for peer traffic. |
| Interrupted intake or adoption | Interrupted copy, changed source and corrupt-byte fixtures | Restart with a partial external download. Only hand off a completed directory. Retry a stopped adoption and compare custody and source. |
| Guest or host capacity exhausted | A process fills a 4 MiB tmpfs to zero available bytes. Import refuses the payload, succeeds after space is released, and reuses a verified 1 MiB staged file on a tight retry. An incomplete 768 KiB file is reclaimed before charging its 1 MiB replacement. | Use a disposable guest allocation and isolated host test pool. Record actual I/O errors and verify source and previously published data survive. |
| Lost catalog or disk | Replica-only recovery with a fresh catalog, renamed primary, retained backup marker and a full hash in the fixture | Restore with the original unavailable on genuinely separate media. Record volume IDs, checksums, elapsed time and every missing item. |

On Linux, run `scripts/test-headless-linux.sh target/release/modelprepper` to rehearse the handoff with 17 synthetic bytes in a fresh temporary directory. This developer drill uses Bubblewrap with unprivileged namespaces, jq and the SQLite CLI. The intake process sees only the writable incoming tree, the consumer sees a read-only published revision, and the recovery process sees only the backup volume and a fresh catalog. An additional 4 MiB tmpfs isolates the full-disk and two-file retry cases from host storage. Each process has its own network namespace. The fixture checks the catalog backup, hashes the recovered bytes, and verifies the new catalog contains zero grants. It needs no VM, torrent client, weights or inference runtime. Its two temporary directories share one underlying filesystem.

To run the same handoff with an external client, pass the path to an installed aria2c as the second argument and the built xtask binary (`cargo build --package xtask`, then `target/debug/xtask`) as the third. The xtask binary serves the torrent web seed inside the sandbox.

```sh
scripts/test-headless-linux.sh target/release/modelprepper "$(command -v aria2c)" target/debug/xtask
```

A private, single-piece torrent points at a 17-byte HTTP web seed on the namespace's loopback interface. The client reads an empty incoming directory and can reach only that fixture server. The drill disables peer discovery and trackers, sets seeding time to zero, checks the completed bytes and waits for the client to exit before import. The vault records `local-baseline`. The same script then checks the replica and rebuilds from the backup. This exercises a real client handoff without contacting PirateFace, Hugging Face or a public swarm. [aria2 BitTorrent options](https://aria2.github.io/manual/en/html/aria2c.html#bittorrent-specific-options)

An always-available VM can run explicit commands now. Current scheduling is one watch pass at the configured check frequency, daily by default. Approval is manual per review. Autonomous admission, provider-assisted curation, unattended recovery and release qualification still have open gates. See [issue 80](https://github.com/blisspixel/ModelPrepper/issues/80) for the operational evidence.
