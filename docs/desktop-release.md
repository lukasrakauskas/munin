# Desktop release checklist

Tag the commit with the version in `Cargo.toml`, for example `v0.1.0`. The Desktop release workflow builds the Linux x86-64 archive, checks that the packaged binary can render a window, and uploads the archive and SHA-256 checksum to a draft GitHub release.

Before publishing a draft, download its package on a clean Ubuntu 24.04 desktop with a Vulkan driver and a working desktop portal. Use two clean desktops or VMs on the same LAN for pairing. Install the archive using the README instructions without a Rust toolchain or source checkout.

1. Launch Munin and confirm the workspace window appears.
2. Use **Open workspace folder** to select an empty local folder through the native picker.
3. Create a note, type Markdown containing Unicode, save, and check the resulting file. Close and reopen Munin to confirm the note loads.
4. Copy note text in Munin and paste it into another desktop application. Copy different text there, paste it into Munin, and verify the resulting file.
5. On each device, open a separate workspace and enable device sync. Pair using **Find nearby devices**, compare the fingerprints, and accept on both devices. Verify that the saved note arrives and that an edit on the second device arrives on the first.
6. Record the tag, package checksum, platform, and observed results in the release notes. Publish the draft after the checks pass.

For Windows and macOS, add the platform package to the workflow and repeat these checks on the corresponding native desktops before listing those downloads.
