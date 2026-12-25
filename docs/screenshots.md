# Current CLI captures

Images under assets render actual command output from the native release executable. They are not generated product mockups or a simulated GUI.

| Image | Captured command |
| --- | --- |
| [Help](assets/cli-help.png) | modelprepper --help |
| [Setup preview](assets/cli-setup.png) | modelprepper setup with a 1 GB example budget and 1 GB reserve |
| [Offline status](assets/cli-status.png) | modelprepper status for a newly initialized demonstration vault |
| [Offline model preview](assets/cli-add.png) | modelprepper add with an example repository and no publisher contact |

Captures show the terminal text view: a verdict, the facts, and one next step. `MODELPREPPER_TEXT=1` selects that view when the capture pipe is not a terminal, and `NO_COLOR=1` keeps the image plain. `--json` remains the pipe default for scripts. Use a supported temporary filesystem with more than 2 GB free. The renderer previews and initializes a fresh temporary vault and removes it after capture. Set the platform temporary directory to a neutral path before producing public screenshots. Source fingerprint and output/image hashes are recorded in [the manifest](assets/captures.json). No capture claims model preservation or offline loading.

The [desktop library (dark)](assets/desktop-library.png), [desktop library (light)](assets/desktop-library-light.png), [desktop settings](assets/desktop-settings.png), [desktop setup](assets/desktop-setup.png), [desktop tools](assets/desktop-tools.png), and [verification result](assets/desktop-verify.png) capture the real native `v0.26.0` window at 1120 by 800 logical pixels (2334 by 1668 rendered) in an isolated synthetic Linux session. They are separate from the CLI manifest.

The synthetic vault holds four local baseline entries, two volumes, two watches, a UTC download window, and a `make-room` retention setting. The verification view checks the two-file synthetic `Qwen/Qwen2.5-7B-Instruct` entry on `primary`. No live publisher or inference service was involved. Recapture after changing desktop views.

## Regenerate

```text
cargo xtask capture
cargo xtask check-captures
```

`cargo xtask capture` builds the release binary and renders the images in Rust with a monospace system font. It is a documentation tool, not a runtime dependency. CI validates committed captures without taking screenshots.

Regenerate after application source, embedded license templates, package/lockfile, or the renderer changes. Freshness checks compare source, raw output, and image hashes. Visual review is still required.
