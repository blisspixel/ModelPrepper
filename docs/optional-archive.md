# Optional encrypted archive

Keep the working vault and runtime local. One disk is enough. ModelPrepper never provisions a cloud account or uploads from `keep`, `watch` or a timer. This recipe uses a separate [rclone](https://rclone.org/crypt/) installation and one explicitly exported BagIt directory. Stop after the local drill for a completely offline workflow.

Use a private destination you control. Check the model terms and your provider's policies before uploading. Encryption still exposes object sizes, counts, activity and some timestamps. The examples do not provide write-once retention. Protect credentials and recovery material separately from the objects.

## Estimate before spending

Check the storage region and pricing for requests, minimum storage duration, retrieval, temporary online copies and outbound data. Budget for a full restore as well as monthly storage. Every generation is a separate upload. Vault quotas do not limit external charges.

| Destination | Storage commitment and recovery |
| --- | --- |
| [S3 Glacier Deep Archive](https://aws.amazon.com/s3/pricing/) | Minimum 180 days for billing. [Standard retrieval](https://docs.aws.amazon.com/AmazonS3/latest/userguide/restoring-objects-retrieval-options.html) typically takes up to 12 hours and bulk up to 48 hours. |
| [Azure Blob Archive](https://learn.microsoft.com/en-us/azure/storage/blobs/access-tiers-overview) | Early deletion charges can apply before 180 days. [Rehydration](https://learn.microsoft.com/en-us/azure/storage/blobs/archive-rehydrate-overview) can take up to 15 hours for a small blob at standard priority. Bulk restores can take much longer. Check [regional rates](https://azure.microsoft.com/en-us/pricing/details/storage/blobs/). |

Keep anything needed tomorrow on local storage. Try a tiny bundle first. An archive kept in the same region or account as another service may become unreachable at the same time.

## Prepare and test locally

The commands use example absolute paths on Linux. Replace them with private, new directories on encrypted storage outside all vault volumes, staging and catalog paths. Allow room for the plaintext export, ciphertext and a separate restore. Stop on any error. Use an eligible sealed plan from `status`. Repeat for its runtime and dependencies.

```text
modelprepper export-bagit --plan PLAN_ID --output /work/bag
modelprepper verify-bagit --bag /work/bag --json
sha256sum /work/bag/tagmanifest-sha256.txt /work/bag/tagmanifest-sha512.txt
rclone config
```

Keep the two digests, plan, commit, bundle ID, runtime recipe, tool versions and a new random destination prefix in a trusted local record. In a dedicated rclone configuration, create a remote named `sealed` of type `crypt`. Its underlying path must be the empty local directory `/work/cipher`. Use standard filename encryption, directory name encryption, content encryption and two different strong generated passwords for password and salt. Save both and the crypt settings offline. Encrypt the config itself. Rclone's default password obscuring is reversible. Never upload this configuration. Avoid command-line passwords.

```text
rclone copy /work/bag sealed: --immutable
rclone check /work/bag sealed: --download
rclone copy sealed: /work/rehearsal --immutable
modelprepper verify-bagit --bag /work/rehearsal --json
sha256sum /work/rehearsal/tagmanifest-sha256.txt /work/rehearsal/tagmanifest-sha512.txt
rclone size /work/cipher
```

Compare both hashes with the original record. Inspect the local ciphertext directory for unexpected names or files. Keep the plaintext and config outside it. Use a fresh directory for each generation. Long filenames may exceed filesystem limits after encryption. Stop if any file was skipped. The [download check](https://rclone.org/commands/rclone_check/) above reads only local files when the crypt path is local.

## Use an existing destination or review a template

Skip deployment if you already have a private bucket or container. Use short-lived identity credentials scoped to the chosen prefix. Separate upload and restore access where possible. Avoid account keys and broad delete rights. Check that no existing lifecycle rule expires your objects. Use only one destination per example.

- **AWS.** The optional [CloudFormation template](../examples/archive/aws.json) creates a private bucket with ACLs disabled, server-side encryption and an HTTPS-only policy. Review a change set for a new stack in the chosen region. Record the BucketName and BucketRegion outputs. No identity permissions are granted. The bucket and policy survive stack deletion or replacement and can continue to incur charges. Monitor abandoned multipart uploads.
- **Azure.** The optional [ARM template](../examples/archive/azure.json) creates a locally redundant StorageV2 account and private `modelprepper` container. Use a dedicated resource group in the intended region. Supply a new globally unique `accountName` with 3 to 24 lowercase letters and digits. Review [what-if](https://learn.microsoft.com/en-us/azure/azure-resource-manager/templates/deploy-what-if) before deploying. The HTTPS endpoint is network reachable. Anonymous and Shared Key access are disabled. Assign limited [Entra data access](https://learn.microsoft.com/en-us/azure/storage/blobs/assign-azure-role-data-access) separately. Deleting the resource group can delete the archive.

Neither template uploads data, schedules transitions, grants the collector credentials or sets an expiration. Use [rclone S3](https://rclone.org/s3/) with AWS provider, region and environment authentication for `awsstore`, or [rclone Azure Blob](https://rclone.org/azureblob/) with the account name and Entra authentication for `azstore`. Keep the crypt configuration separate from the cloud remote. An S3-compatible endpoint may have different classes or checksums. Confirm its behavior before using any provider-specific flag.

## Upload ciphertext only

Replace BUCKET and GENERATION with your destination and unused opaque prefix. The following previews can contact the provider and incur request charges. Inspect the source and destination before intentionally removing `--dry-run` from the chosen command. Never point a cloud command at the vault, plaintext bag or decrypted remote.

```text
rclone copy /work/cipher awsstore:BUCKET/GENERATION --s3-no-check-bucket --s3-storage-class DEEP_ARCHIVE --immutable --dry-run
rclone copy /work/cipher azstore:modelprepper/GENERATION --azureblob-no-check-container --azureblob-access-tier Archive --immutable --dry-run
```

Use [copy](https://rclone.org/commands/rclone_copy/) with a new prefix each time. Avoid sync and move. The immutable flag is a client precaution. A storage administrator can still change objects. Confirm inventory, tier, sizes, failed requests and billed usage with the provider. An upload receipt does not prove recoverability. Do not delete local originals.

## Recover without the original vault

1. Request temporary restoration of every S3 object in the generation, or rehydrate the Azure blobs to an online tier. Wait for completion. Check retrieval costs and the S3 restore window before downloading.
2. Copy the raw prefix into a new empty local folder. For example, run `rclone copy awsstore:BUCKET/GENERATION /recovery/cipher --immutable` or `rclone copy azstore:modelprepper/GENERATION /recovery/cipher --immutable`. Do not reuse an archival upload tier flag.
3. Disconnect. Recreate a crypt remote named `returned` over `/recovery/cipher` using the exact saved settings and both passwords. Do not point it back at the old local ciphertext.
4. Run the following commands. Stop on any error. Compare the digests with the separately saved values and inspect the verified bundle identity before importing.

```text
rclone copy returned: /recovery/bag --immutable
modelprepper verify-bagit --bag /recovery/bag --json
sha256sum /recovery/bag/tagmanifest-sha256.txt /recovery/bag/tagmanifest-sha512.txt
```

Import with `modelprepper import-bagit --config /recovery/new-vault.toml --bag /recovery/bag` into a separately [initialized vault](getting-started.md). This creates a local baseline. Run a [disconnected task](offline-tools.md) before marking a kit usable. On failure keep the originals, record the failed generation and use a fresh restore directory for the next attempt.

## Reproduce the local transport test

From a source checkout, run the following with a trusted local rclone binary. The temporary fixture uses isolated config, verifies a round trip and rejects corrupted ciphertext. It does not test provider credentials, deployment, billing or cloud retrieval.

```text
cargo build --locked --release
cargo xtask test-cold-storage --binary target/release/modelprepper --rclone /usr/bin/rclone
```
