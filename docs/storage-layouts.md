# Choose a storage layout

Start with the free space you can spare today. A 1 TB laptop with 320 GB free has a different budget from an empty 1 TB drive. Keep room for the operating system, other files and a download in progress.

| Machine | Where to put the library | First check |
| --- | --- | --- |
| Laptop with a shared 500 GB disk | With 80 GB free, try a 15 GB limit and a 20 GB reserve. | That leaves 45 GB for temporary files and other work beyond the reserve. Reduce the limit if your other applications need more. |
| Raspberry Pi with a USB drive | On compatible 64-bit ARM Linux, use the ARM64 CLI. Keep the catalog on local system storage. Put models and downloads in separate folders on the attached ext4 drive. | [Verify the mount by UUID](headless-linux.md#place-the-files) before initialization and after reboot. FAT and exFAT are refused. Stop writers before ejecting. |
| Apple silicon Mac with 1 TB | Choose an empty folder on local APFS. With 320 GB free, try a 150 GB storage limit and a 100 GB reserve. | That leaves 70 GB beyond the limit and reserve. Check the largest planned download against this margin. |
| PC with a 30 TB USB disk | Check the mount and choose a folder on the NTFS or ext4 disk for originals. Add a [backup disk](desktop.md#add-a-backup-disk) on separate hardware. | Each complete copy must fit on one volume. Two 15 TB disks cannot hold one 20 TB copy. |
| NAS with 100 TB | Prefer one compatible writer on the NAS with a local catalog and local staging. Alternatively use one desktop writer with local catalog and staging, with only the model files on mounted SMB or NFS. | Test a small copy, disconnect, reconnect and verify. The filesystem checks allow these shares. Live share behavior is unqualified. |
| Archive with 100 PB | Treat this as a capacity study. Pilot one isolated vault on a small dataset with a single writer. | The parser accepts `100PB`. There is no qualification at this scale. Measure catalog growth, verification time, backup and recovery before expanding. |

## Preview a local vault

On a Mac with the example free space above, choose **Preview storage** in Desktop or run this command for a new vault.

```sh
modelprepper setup --root "$HOME/ModelPrepper" --budget 150GB --reserve 100GB
```

Check the paths and amounts. To create the vault, repeat the command with `--yes`. Omit `--reserve` to keep 10% of the space available at setup, up to 20 GB. The saved amount stays fixed as you fill the disk.

For separate catalog and model locations, use [config init](headless-linux.md#place-the-files) instead. Set `transfer.stage_path` to a dedicated local downloads folder outside the catalog and model folders before fetching. The default downloads folder is usually beside the models folder, which can put it on a network share.

## Use a removable disk

1. Keep the catalog and configuration on the computer when the models drive will often be unplugged. Use a separate downloads folder on the models disk. Choose a supported filesystem such as ext4 on Linux, APFS on macOS or NTFS on Windows.
2. Before the first write, confirm the device and mount point in your OS. An empty mount folder can still exist on the system drive when the device is absent. Desktop checks the previewed folder identity again at creation. A fresh CLI setup invocation makes a new preview internally.
3. To disconnect, pause downloads or stop a verification or replica at a checkpoint. Wait for the job to return, close the app, check for other writers and eject through the OS. During publication leave both drives connected.
4. On reconnect, use the original mount path or Windows drive letter. Run `modelprepper status` and check the volume before retrying. If it is missing or the marker disagrees, restore the original mount. Never copy a marker to a replacement drive or initialize the empty mount point.

A marker helps detect the wrong disk. A cloned marker cannot prove independent hardware. Test recovery without the original before counting a backup.

## Before filling a disk

- The storage limit applies separately to each configured volume. The free-space reserve protects room on the destination. Budget separately for staging and publication, which can overlap. [Workspace measurements](validation-drills.md#workspace-overlap) are examples. The application has no general peak-space bound.
- Run `modelprepper settings` to inspect the paths and limits. Run `modelprepper status` to check mounted volumes. Keep one writer host per vault. Never share a writable volume between independent catalogs.
- Keep the configuration and a [catalog backup](desktop.md#back-up-the-catalog) separately from the models. Verify a second copy on independent media and [try an offline restore](validation-drills.md#offline-task-and-restore) before relying on it.
