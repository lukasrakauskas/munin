# Munin

<img src="assets/munin-logo.svg" alt="Munin raven" width="128">

A local Markdown workspace built with Rust, Rune and RuneKit. Your notes stay plain `.md` files—no account, server or cloud required.

## One document, live preview

Each note is one continuous document. Headings, emphasis, lists, quotes, code, links and tasks are styled while you write, in the same field and with the same fonts that you read. There is no Write/Read switch and no block to open first.

![Live Markdown editing](docs/images/live-edit.png)

Markdown marks such as `**` and `#` are hidden until the caret touches the text they belong to. Their space is always reserved, so showing them does not move the text. Link targets, tables, images, diagrams, rules and properties show their result, and show their source when the caret enters them. Images and Mermaid diagrams keep their preview below the source while you edit.

Enter continues a list, task list or quote, and ends it on an empty item. Tab and Shift+Tab indent and outdent list items. Selection, copy, cut, paste and undo work across the whole note. Munin never rewrites the Markdown that you did not edit; whitespace, CRLF and Unicode stay as they are.

Fenced code blocks have a **Copy** button, also inside quotes and lists. It copies the code without the fences and does not move the caret. [Code-copy preview](docs/images/markdown-copy-dark.png).

Mermaid renders locally without JavaScript, a browser or network service. Unsupported diagram syntax stays readable as code. Remote images are not downloaded automatically. Click a checkbox to check or uncheck it; the caret stays where it was. To edit the marker itself, move the caret into it with the arrow keys. Click a table cell to edit its source with the caret at the clicked character. Undo restores its previous state. Choose **Workspace tasks** in the launcher to find open tasks by text or note path, then select a task to jump to its marker.

[Dark live preview](docs/images/workspace-dark.png) · [Table editing](docs/images/live-table-edit.png) · [Narrow layout](docs/images/workspace-narrow.png) · [Sample note](docs/examples/rendered-note.md)

## Properties and tags

YAML front matter at the top of a note shows as a compact list of properties. Click it to edit the source. Add tags with `tags:` in the front matter or as `#tag` in the text; nested tags such as `#work/client` are supported.

Choose **Find by tag…** in the launcher to list every tag and the number of notes that use it, then select a tag to see its notes. A parent tag also lists the notes of its nested tags. Click a tag in the properties or in the text for the same list.

## Image attachments

Paste a screenshot into an open note or choose **Insert image…** from the launcher. Munin copies still PNG and JPEG images into `.munin-attachments/` and inserts a relative Markdown reference. Remote URLs are never downloaded. A broken-image icon and the alt text appear if the copy is missing or unreadable.

Images can be up to 8 MiB and 4096 × 4096 pixels. A workspace can retain up to 256 image copies or 32 MiB of image data. The reading view decodes up to 64 megapixels of images per note. Paired devices running attachment-capable versions exchange referenced images over the same authenticated connection as the notes. Older versions still sync Markdown and show the image's alt text.

Inserting a replacement creates a new copy, unless the same image already exists. Editing or removing the reference leaves the old copy on disk. Choose **Clean unused image attachments** in the launcher to move copies that no note references into workspace history; **Clear workspace history** removes them permanently. A missing copy can arrive on the next sync from a peer that still has it and shares a note referencing it.

## Jump between files and actions

**Ctrl/Cmd+K** opens the combined launcher. Search by name or fuzzy initials, use ↑/↓ and Enter, or click a result. The **All**, **Files** and **Actions** tabs filter the list; prefix a query with `>` for actions or `/` for files. Shortcuts appear beside commands. Escape or an outside click dismisses the palette and returns editor focus.

![Command palette](docs/images/command-palette-dark.png)

**Ctrl/Cmd+O** is a file-only quick switcher with recent notes first. **Ctrl/Cmd+P** opens actions. **Ctrl/Cmd+F** searches the current unsaved note and jumps to the selected match. The palette includes formatting, headings, links, task checkboxes, note/folder creation, rename/delete, workspace selection, appearance, refresh and undo/redo. Actions unavailable in the current workspace are disabled.

**Ctrl/Cmd+Shift+F** or the launcher's **Content** tab searches text across workspace notes, including unsaved edits to the current note. Each result shows the note's path and matching context. Press Enter or click a result to jump to the match. Search runs locally and refreshes while open so external edits, renames and deletions appear.

Choose **Find and replace** from workspace search or the command palette. Enter literal, case-sensitive text and choose **Preview** to see the before and after snippets in saved notes. Use each checkbox to include or exclude a match or a whole file. **Apply selected** reports which notes changed and which could not be updated. Save any open edits before previewing that note. If a file changed since the preview, review a fresh preview before applying replacements to it. Leave **Replace with** empty to remove the matching text.

[File switcher](docs/images/file-switcher.png) · [Light palette](docs/images/command-palette-light.png)

## Quick capture

Use **Open today's note** (Ctrl/Cmd+Shift+D) to open or create a note named for your local date. **Daily notes folder** changes the workspace-relative folder from `Daily`. Leave the folder blank to use the workspace root.

Save editable Markdown templates in the workspace's `Templates` folder. Choose **New note from template** in the launcher, select a template, and name the new note. `{{title}}` expands to the note's filename without its extension and `{{date}}` expands to the local date.

## Note links

Choose **Insert link to note** in the launcher to search workspace notes and insert a standard relative Markdown link. Links can include a heading fragment such as `#quick-start`. Wikilinks such as `[[Note]]`, `[[folder/Note#Heading]]` and `[[Note|label]]` also work. A name without a folder finds the note anywhere in the workspace.

Choose **Backlinks** to open notes that link to the current path with either kind of link. When a note or folder is renamed, Munin updates affected links across the workspace and keeps the previous note text in **Note history**. If a note cannot be read or written, Munin updates the others and names the ones it skipped.

Use **Back** and **Forward** in the launcher or Ctrl/Cmd+Alt+Left/Right to return to an earlier reading position. **Note outline** lists the current headings by level and jumps to the heading you select.

## Export a note

Choose **Export note as HTML…** in the launcher to save the current note as one HTML file with its images included. To make a PDF, open the file in a browser and print it.

## Shortcuts

`Ctrl` on Windows/Linux; `Cmd` on macOS. Supported bindings follow Obsidian's command palette, quick switcher and editing conventions. **K is deliberately overridden for the combined launcher requested for Munin**, rather than Obsidian's insert-link shortcut; insert links through the palette.

| Shortcut | Action |
| --- | --- |
| Ctrl/Cmd+K | Files and actions |
| Ctrl/Cmd+P | Command palette |
| Ctrl/Cmd+O | Quick switcher |
| Ctrl/Cmd+F | Find in note |
| Ctrl/Cmd+Shift+F | Search workspace |
| Ctrl/Cmd+, | Settings and device sync |
| Ctrl/Cmd+N | New note |
| Ctrl/Cmd+S | Save |
| Ctrl/Cmd+W | Close note |
| Ctrl/Cmd+B / I | Toggle bold / italic |
| Ctrl/Cmd+E | Start or stop editing the note |
| Ctrl/Cmd+Shift+K | Delete current line |
| Ctrl/Cmd+Backslash | Toggle left sidebar |
| Ctrl/Cmd+Z | Undo |
| Ctrl/Cmd+Shift+Z | Redo (Ctrl+Y also works on Windows/Linux) |

Native clipboard and character/word/line selection shortcuts remain available. Ctrl+Home/End on Windows/Linux and Cmd+Up/Down on macOS go to the start or end of the note. Open the workspace folder with the sidebar folder button or the **Open workspace folder** palette action.

## Themes

Choose a palette in **Settings → General → Appearance**. Changes apply immediately to the workspace, editor, launcher and settings, and are remembered across restarts. The sidebar appearance button and the palette’s **Cycle appearance** action cycle through every theme.

- **System**, **Light**, **Dark** preserve Munin’s original appearance. Only System follows your desktop’s light/dark preference.
- **Tango**, **Solarized Light / Dark**, **Gruvbox Light / Dark**, **Dracula**, and **Nord** adapt familiar terminal palettes to the whole app. Some secondary/accent colors are adjusted for readable UI contrast.
- **GitHub Light / Dark** use GitHub-like neutral surfaces with yellow/amber selection, highlights and focus accents rather than blue.

[Theme picker](docs/images/theme-picker-light.png) · [Narrow picker](docs/images/theme-picker-narrow.png) · [GitHub Light](docs/images/theme-github-light.png) · [GitHub Dark](docs/images/theme-github-dark.png)

## Workspace and safety

Right-click the sidebar or its entries for file/folder/workspace actions. Context actions target the clicked entry, not whichever note is active. Folder deletion is confirmation-gated: Munin moves the whole folder tree, including non-Markdown files, to **Recently deleted** as one recoverable entry. Restoring a folder brings back its nested folders and files; if the original path is occupied, Munin suggests a ` (restored)` path. The sidebar reserves native traffic-light space on macOS; hiding it moves header controls clear of the buttons, and fullscreen reclaims the space.

The sidebar, search, links and sync skip hidden folders and the `node_modules`, `target` and `vendor` folders. Munin follows changes that other programs make to the workspace, with or without device sync.

Changes save after a pause and before switching files. Munin checkpoints unsaved edits locally and offers to restore or discard them after an interruption. If the original file changed or disappeared, use **Review disk changes** and **Save a copy** to keep working. Workspace, current note and appearance are remembered. Launcher recents are session-local and update when notes are renamed.

Open **Note history** from the launcher to preview, copy, or restore earlier Markdown. **Recently deleted** lets you restore deleted notes and folders to their original paths or choose new paths. Restored notes, folders, and revisions sync like ordinary changes when device sync is on.

On each device, Munin keeps up to 25 saved revisions per note by default. The five most recent revisions always stay within that limit. Older ones are thinned to one for each ten minutes of the last day and one for each earlier day, so a long editing session does not push out last week's text. History follows a note when you rename it. In **Settings → Privacy**, you can keep from 1 to 500 revisions per note and choose how many deleted notes and folders to keep (0 keeps all, up to 10,000). Deleted copies stay until restored, pruned by the configured limit, or cleared. Use **Clear workspace history** to permanently remove saved revisions, deleted-note and folder copies, and archived unused attachments from this device; this also removes history the workspace had retained. Sync's merge history, device pairing, and other devices' local copies are stored separately.

Use **Settings → General → Backup & restore**, or the launcher actions **Export workspace backup…** and **Restore workspace backup…**, to save or restore a portable `.munin-backup` archive. The archive contains Markdown notes and image attachments and has integrity checks. It excludes `.munin-sync` private state, so pairing and sync history stay local. Restore keeps notes that are not in the backup, replaces notes with matching paths, and keeps the previous text in **Note history**. A workspace backup is not a substitute for pairing when you want to move sync metadata to another device.

## Your notes, on your devices

Open **Settings & device sync** in the sidebar, use the header gear with the sidebar hidden, or press **Ctrl/Cmd+,**. Desktop settings has **General**, **Sync & devices**, and **Privacy** tabs. Sync uses a compact workspace/identity column beside a wider connection panel; appearance and privacy explanations live in their own tabs.

![Device sync settings](docs/images/sync-settings-dark.png)

### On the same network: no invitation to send

1. Open a workspace on each device and choose **Enable device sync**.
2. In **Sync & devices**, choose **Find nearby devices** on both.
3. Choose **Connect** beside the other device. Compare the short verification fingerprint shown on both screens, then **Accept on both devices**. Requests expire after 90 seconds; discovering a name alone never grants access.
4. Keep both Sync tabs open until the first exchange completes. A short rune-fx sparkle/glow celebrates the new pairing once—not every autosync. Reduced motion keeps the success message without travelling effects.

Nearby advertises your device name, public endpoint key and direct IP addresses over local multicast for at most ten minutes. It stays active if you leave settings, until you stop discovery, pause sync, switch workspace, close Munin or the window expires. It publishes no workspace names, notes, invitation capabilities or private keys. Already-trusted devices can refresh their local connection routes without approving again. Guest Wi-Fi isolation, blocked multicast, firewalls or denied local-network permission can prevent discovery.

### Other networks or blocked discovery: invitation fallback

Choose **Create invitation**, then **Copy invitation**. Privately send it to the other device, paste it into the invitation field and choose **Accept invitation**. Long codes stay selectable inside their own scroll area; Copy/Revoke remain outside the selection. Each invitation expires after ten minutes and approves one device. Completing a new nearby pairing revokes any unused invitation that is cleared from the UI.

After pairing, edit offline as usual; paired devices retry automatically when both are available. Choose **Sync now** in **Sync & devices** to save the open note, flush local changes and contact every paired device immediately. Sync errors include a suggested action, usually **Sync now**; raw connection details stay in the in-memory diagnostics log instead of the visible message.

No account or hosted document service is required. **Automerge** merges concurrent text edits; **iroh** provides authenticated, end-to-end encrypted QUIC connections with direct links and relay fallback. Settings reports the last successful exchange and individual device errors—not merely whether sync was enabled. Existing notes on both devices are kept; colliding filenames get deterministic `(conflict …)` copies. Concurrent edits survive a concurrent deletion. Renames propagate when removed/added content identifies a unique match; otherwise they become delete/create operations.

Colliding copies appear in a banner and in **Sync & devices**. Choose **Review conflict** (or the **Review sync conflicts** command) to compare both versions. You can use the conflict copy, keep the original and remove the copy, rename the copy, or merge by keeping the original and appending the copy below it with a `---` separator. Resolutions sync like ordinary edits.

To troubleshoot connection problems, choose **Export diagnostics…** in **Sync & devices**. The `munin-diagnostics/1` JSON report includes app and platform versions, workspace and sync counts, and sanitized error contexts. It excludes note text, paths, device IDs, invitation codes, peer names, URLs and IP addresses. Review the file before sharing it.

[General tab](docs/images/settings-general-light.png) · [Privacy tab](docs/images/settings-privacy-dark.png) · [Invitation fallback](docs/images/sync-pairing-dark.png) · [Pairing FX preview](docs/images/pairing-success-rune-fx.png) · [Narrow fallback](docs/images/sync-settings-narrow-light.png)

### Privacy, trust and recovery

- Sync is **opt-in per workspace**. Pause stops its network worker without removing notes, device trust or merge history. Even filesystem errors do not prevent pausing.
- Pairing grants access to the **whole selected Markdown workspace**, including retained CRDT history. Treat invitation codes as secrets.
- Trust is explicit, not transitive. Pair the devices that should exchange directly. A connected intermediate device can carry merged history, but if it is offline, devices without a pairing cannot talk directly.
- **Remove** revokes that endpoint's access on this device and closes existing sessions. It does not erase copies already received or revoke access through other trusted devices; remove a lost device everywhere.
- iroh's default public relays and address discovery can observe connection metadata. Relays cannot read note contents. Notes, private keys and CRDT history are **not encrypted at rest**.
- Private local state lives in `.munin-sync/`, excluded from the browser and sync. **Never copy that directory to a different device**; pair it instead. On Unix the directory is owner-only and newly created metadata files are private. Only one Munin process can sync a given workspace.
- This is sync, **not a backup**: deletions propagate and history can include deleted text. Use **Export workspace backup** for notes and images. If metadata is damaged, pause sync, close Munin and back up the Markdown files **and** `.munin-sync` before repairing/restoring it. Restoring a workspace backup does not restore sync metadata. Resetting metadata creates a new identity/history and requires re-pairing; do not reset one peer casually.
- Sync covers Markdown and referenced Munin image attachments. Empty folders, symlinks and nonportable paths stay local. Markdown limits: 8 MiB per note, 32 MiB total note text / saved sync history, 10,000 note records including tombstones, and 64 approved devices. Over-limit or unsafe inputs show errors rather than being silently skipped.
- Incoming changes preserve buffered edits, but reset the current note's stale undo history when its source changes remotely. Both apps must run at overlapping times; sync does not continue after closing Munin.

## Download Munin

Verified desktop builds are listed on the [Releases page](https://github.com/lukasrakauskas/munin/releases). The Linux x86-64 archive targets Ubuntu 24.04 or a compatible system. Download the archive and its checksum, then extract and run it:

```sh
sha256sum --check munin-vVERSION-linux-x86_64.tar.gz.sha256
tar -xzf munin-vVERSION-linux-x86_64.tar.gz
./munin-vVERSION-linux-x86_64/munin
```

Replace `vVERSION` with the release tag. Use a graphical desktop session with a Vulkan driver and a working XDG desktop portal for folder selection. On a minimal Ubuntu installation, install the runtime libraries and a portal backend that matches your desktop:

```sh
sudo apt install libvulkan1 libxkbcommon0 libxkbcommon-x11-0 xdg-desktop-portal-gtk
```

### macOS and Windows

The release workflow also builds `munin-vVERSION-macos-aarch64.zip`, `munin-vVERSION-macos-x86_64.zip` and `munin-vVERSION-windows-x86_64.zip`, each with a SHA-256 checksum. They are listed on the Releases page after native verification. The builds are not notarized or signed with a publisher certificate, so macOS Gatekeeper and Windows SmartScreen show a warning at the first start.

See the [desktop release checklist](docs/desktop-release.md) for platform verification.

## Run and develop

```sh
cargo run --release
```

Linux folder selection uses the XDG desktop portal. Build dependencies include `libxkbcommon-dev` on Debian/Ubuntu.

```sh
cargo fmt --check
cargo test
cargo clippy --all-targets -- -D warnings
cargo build
```

See [UI verification](docs/ui-verification.md) for headless checks, screenshots and known platform limitations. Rune is pre-release and pinned to a Git revision; Linux is the development platform. Native macOS/Windows behavior requires verification on those systems.
