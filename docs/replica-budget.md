# Size a first replica for each original

Use the local catalog to compare two plans. The first adds a copy for each original with no recorded replica. The second also sets aside space for originals whose replicas have no successful verification on record or whose latest checks found damage. The models and backup disks can be offline.

```text
modelprepper replica-budget --config config.toml
modelprepper replica-budget --config config.toml --available-bytes 2000000000000 --json
```

Supply a usable payload allowance in bytes. Leave room separately for bundle metadata, filesystem allocation, staging and your free-space reserve. The example compares a decimal 2 TB allowance. The command does not inspect destination capacity, apply a volume quota or reserve any space.

## Read the estimate

- `originals_without_backup` counts plans with no recorded replica, as in `brief`. Only those plans contribute to the first-copy budget. Each plan needs its own payload, even if other plans record identical files.
- `known_payload_bytes` sums the measured portion. If any first copy lacks usable size evidence, `unmeasured_originals` counts those gaps and `required_payload_bytes`, `fits_payload` and `shortfall_bytes` are null. Without an allowance, the last two fields are null even when the total is known.
- `entries` lists originals in plan ID order. Check `needs_first_replica`, `payload_bytes`, `protected` and `original_status`. Protection against removal does not create a second copy.
- `originals_without_verified_replica` counts plans with no verified replica, including all plans without backups. `verified_replica_budget` repeats the size, fit and shortfall fields for one full new copy per such plan. Both estimates use the same allowance. Compare them without adding the two totals together. Check existing copies first. Verifying a good copy may save space, and a damaged original may need recovery before copying.
- `latest_verified_replica_volume` and `latest_verified_replica_at` give the volume label and UTC time of the newest successful check among replicas whose last recorded check succeeded. Equal times select the first label in lexical order. Both fields are null if none qualifies. Each replica must have a distinct catalog volume identity. A past check cannot establish current health or physical independence.

For example, if two originals have payloads of 6 GB and 4 GB and only the first has a recorded replica, the first-copy budget is 4 GB. If the recorded replica is damaged, both originals still lack a verified replica. The second estimate is 10 GB. An allowance of 8 GB covers the first plan and leaves the second 2 GB short.

## Limits and next steps

The reader takes the vault writer lock for a consistent inspection. It requires an initialized schema-12 catalog and refuses more than 10,000 originals. The estimate reads integer `size_bytes` values from the catalog manifest. An empty list, unreadable size, per-manifest overflow or manifest over 16 MiB leaves the size unknown. Each estimate handles unknown sizes independently. Overflow across measured copies in either estimate fails the command.

A valid report exits successfully even with a shortfall or unknown total. The command never contacts a publisher, rehashes payloads, edits the catalog or creates a replica. It cannot establish whether two volume labels share physical storage. Check the underlying disks and host backup settings, especially on a virtual machine. See [storage and recovery](storage.md) for the separate copy and verification steps.
