# Size a first replica for each original

Use the local catalog to estimate how much payload space you need to give every original at least one recorded replica. The models and backup disks can be offline.

```text
modelprepper replica-budget --config config.toml
modelprepper replica-budget --config config.toml --available-bytes 2000000000000 --json
```

Supply a usable payload allowance in bytes. Leave room separately for bundle metadata, filesystem allocation, staging and your free-space reserve. The example compares a decimal 2 TB allowance. The command does not inspect destination capacity, apply a volume quota or reserve any space.

## Read the estimate

- `originals_without_backup` counts plans with no recorded replica, as in `brief`. Only those plans contribute to the first-copy budget. Each plan needs its own payload, even if other plans record identical files.
- `known_payload_bytes` sums the measured portion. If any first copy lacks usable size evidence, `unmeasured_originals` counts those gaps and `required_payload_bytes`, `fits_payload` and `shortfall_bytes` are null. Without an allowance, the last two fields are null even when the total is known.
- `entries` lists originals in plan ID order. Check `needs_first_replica`, `payload_bytes`, `protected` and `original_status`. Protection against removal does not create a second copy.
- `originals_without_verified_replica` also counts plans whose only replicas are damaged or have no verification history. Use the verified, damaged and unverified replica counts to plan separate checks or repairs. A record of successful verification only describes an earlier check.

For example, if two originals have payloads of 6 GB and 4 GB and only the first has a recorded replica, the first-copy budget is 4 GB. If the recorded replica is damaged, both originals still lack a verified replica. Inspect the damaged copy separately.

## Limits and next steps

The reader takes the vault writer lock for a consistent inspection. It requires an initialized schema-12 catalog and refuses more than 10,000 originals. The estimate reads integer `size_bytes` values from the catalog manifest. An empty list, unreadable size, per-manifest overflow or manifest over 16 MiB leaves the size unknown. Overflow across measured first copies fails the command.

A valid report exits successfully even with a shortfall or unknown total. The command never contacts a publisher, rehashes payloads, edits the catalog or creates a replica. It cannot establish whether two volume labels share physical storage. Check the underlying disks and host backup settings, especially on a virtual machine. See [storage and recovery](storage.md) for the separate copy and verification steps.
