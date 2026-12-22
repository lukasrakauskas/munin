# Desktop release checklist

Tag the commit with the version in `Cargo.toml`, for example `v0.1.0`. The Desktop release workflow builds the Linux x86-64 archive, the macOS app for Apple silicon and Intel, and the Windows x86-64 archive. It checks that each packaged binary can render, opens a native X11 window on Linux, and uploads the archives and SHA-256 checksums to a draft GitHub release.

Before publishing a draft, download its package on a clean Ubuntu 24.04 desktop with a Vulkan driver and a working desktop portal. Use two clean desktops or VMs on the same LAN for pairing. Install the archive using the README instructions without a Rust toolchain or source checkout.

1. Launch Munin and confirm the workspace window appears.
2. Use **Open workspace folder** to select an empty local folder through the native picker.
3. Create a note, type Markdown containing Unicode, save, and check the resulting file. Close and reopen Munin to confirm the note loads.
4. Copy note text in Munin and paste it into another desktop application. Copy different text there, paste it into Munin, and verify the resulting file.
5. On each device, open a separate workspace and enable device sync. Pair using **Find nearby devices**, compare the fingerprints, and accept on both devices. Verify that the saved note arrives and that an edit on the second device arrives on the first.
6. Record the tag, package checksum, platform, and observed results in the release notes. Publish the draft after the checks pass.

Repeat these checks with the Windows and macOS packages on the corresponding native desktops before you publish those downloads. The macOS app has an ad-hoc signature and is not notarized; the Windows binary is not signed. Record the Gatekeeper and SmartScreen steps that were necessary.

## Initial Linux validation

The [first Ubuntu CI archive](https://github.com/lukasrakauskas/munin/actions/runs/46481072367) passed a checksum check and launched from its extracted directory in an isolated Ubuntu 24.04.5 environment. The native GTK folder picker selected the workspace, Munin saved Markdown and exchanged Unicode text with GTK through the X11 clipboard, and two Munin processes compared matching nearby fingerprints and synced a note and its edit in opposite directions. The two processes used separate workspace folders and identity files on one host. The release checklist also calls for two clean desktops or VMs on the same LAN.
