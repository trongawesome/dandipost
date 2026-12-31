# Releasing Dandipost

How a release is built, what the release workflow does, and what is still needed before a non-technical user can install Dandipost without security warnings. The workflow has run four times for test versions (`v0.1.0-test.1` to `v0.1.0-test.4`, December 2026, under the app's old name, Posta). In the last one macOS arm64 was signed and notarised, and Windows and Linux built; macOS x64 didn't, because GitHub had no computer free for it.

## What the release workflow produces

`.github/workflows/release.yml` runs when a tag like `v0.1.0` is pushed (or by hand, with an existing tag). It:

1. Creates a **draft** GitHub release for the tag, with generated notes.
2. Builds the desktop app with [tauri-action](https://github.com/tauri-apps/tauri-action) and uploads the installers to the draft:

   | Target | Runner | Files (Tauri's default bundle targets, `"targets": "all"`) |
   |---|---|---|
   | macOS arm64 (`aarch64-apple-darwin`) | `macos-latest` | `.dmg`, `.app.tar.gz` |
   | macOS x64 (`x86_64-apple-darwin`) | `macos-latest`, cross-compiled | `.dmg`, `.app.tar.gz` |
   | Windows x64 (`x86_64-pc-windows-msvc`) | `windows-latest` | `.msi`, `-setup.exe` (NSIS) |
   | Linux x64 (`x86_64-unknown-linux-gnu`) | `ubuntu-22.04` | `.deb`, `.rpm`, `.AppImage` |

3. Builds the standalone `dandipost` and `dandipost-mcp` programs for the same four targets and uploads one archive per target (`dandipost-cli-<tag>-<target>.tar.gz`, `.zip` on Windows) with a `.sha256` file. Each archive also holds `LICENSE`, `NOTICE` and `README.md`.

4. When the update signing key is set, adds `latest.json`, which installed copies read to find the update (see "Auto-update").

The release stays a draft until someone publishes it.

## Release checklist

1. Make sure `main` is green in CI (`ci.yml`).
2. Set the new version in all three places (they must match):
   - `Cargo.toml`, `[workspace.package] version`
   - `apps/desktop/package.json`, `version`
   - `apps/desktop/src-tauri/tauri.conf.json`, `version`
3. Run `cargo build` once so `Cargo.lock` picks up the new version, and commit.
4. For a big release, decide on a What's New screen (`apps/desktop/src/whats-new`), and delete the last one's folder.
5. Tag and push: `git tag v0.2.0 && git push origin v0.2.0`.
6. Wait for the `Release` workflow. Check in each job's log whether signing ran or was skipped (each signing step prints one line saying which).
7. Download every installer from the draft and install it on a clean machine of that OS: macOS arm64, macOS x64 (Intel), Windows 10 or 11, and at least one Debian-based and one Fedora-based Linux. Open the app, connect a test channel, schedule and publish a post.
8. Edit the release notes: what changed, known issues, and which platforms work.
9. On the website (its own repository), replace "Keep me updated" with the download, add `downloadUrl` in `src/app/page.tsx`, and change the "no installer" line in `src/lib/llms.ts`. In this repository, change "Status" in `README.md`.
10. Check the draft has `latest.json`, with every kind of computer in it. Then publish the release: that offers it to every installed copy.

## Installing without security warnings

Without the steps below, every OS warns or blocks. What a user sees today with the unsigned builds:

| OS | Unsigned build |
|---|---|
| macOS | Gatekeeper refuses to open the downloaded app ("cannot be opened because Apple cannot check it for malicious software" or "is damaged"). The user has to override it in System Settings > Privacy & Security, which is not reasonable to ask of a non-technical user. |
| Windows | Microsoft Defender SmartScreen shows "Windows protected your PC"; the user has to click "More info" then "Run anyway". |
| Linux | No OS-level signing check for `.deb`, `.rpm` or `.AppImage` files installed by hand. |

### macOS: Developer ID signing and notarisation

Needed:

- A **paid Apple Developer Program membership** (individual or organisation). Organisations need a D-U-N-S number to enrol.
- A **Developer ID Application** certificate, created by the account holder in the Apple Developer account, exported with its private key as a `.p12` file.
- Credentials for notarisation, either:
  - an Apple ID with an app-specific password, plus the Team ID, or
  - an App Store Connect API key (issuer id, key id and the `.p8` file).

Repository secrets read by `release.yml`:

| Secret | Value |
|---|---|
| `APPLE_CERTIFICATE` | The `.p12` file, base64-encoded (`base64 -i cert.p12`) |
| `APPLE_CERTIFICATE_PASSWORD` | The password the `.p12` was exported with |
| `APPLE_SIGNING_IDENTITY` | The certificate's name, for example `Developer ID Application: Name (TEAMID)` |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | Apple ID notarisation (password = app-specific password) |
| `APPLE_API_ISSUER`, `APPLE_API_KEY`, `APPLE_API_KEY_P8` | API-key notarisation instead (`APPLE_API_KEY_P8` = contents of the `.p8` file) |

When `APPLE_CERTIFICATE` and `APPLE_SIGNING_IDENTITY` are present, the Tauri CLI signs the app; when notarisation credentials are also present it notarises and staples it. When they are absent the step prints "skipped" and the build continues unsigned.

#### Signing your own builds

`make package` signs with a Developer ID certificate from your login keychain when you name it once on that computer:

```sh
git config --local dandipost.signingIdentity "Developer ID Application: Name (TEAMID)"
```

Without it macOS sees every build as a new program, so the keychain asks for permission again after each install. These builds are signed but not notarised: fine on your own Mac, not for giving to others. The name stays in this copy's `.git/config`.

Not covered yet: the standalone `dandipost` and `dandipost-mcp` binaries in the CLI archives are not signed or notarised. Downloaded with a browser, macOS will block them too. They need `codesign --options runtime` with the same Developer ID certificate and a `notarytool submit` of the zip, added to the `binaries` job. If they are shipped inside the app bundle instead (see "Bundling the CLI and MCP server" below), Tauri signs them with the app.

### Windows: code signing

Needed: a code-signing certificate from a certificate authority, or a cloud signing service. Options, all paid:

- An OV (organisation validated) or EV (extended validation) code-signing certificate from a certificate authority. Since 2023 these private keys must live on a hardware token or cloud HSM, so a plain `.pfx` file is often not what you get; you may need the CA's cloud signing tool instead, wired in through Tauri's `bundle.windows.signCommand`.
- Microsoft's cloud signing service (Azure Trusted Signing / Artifact Signing). It needs an Azure subscription and identity validation, and has eligibility rules for individuals and organisations; check the current terms. It is used from Tauri through `signCommand`.

`release.yml` handles the simple case, a certificate available as a `.pfx` file:

| Secret | Value |
|---|---|
| `WINDOWS_CERTIFICATE` | The `.pfx` file, base64-encoded |
| `WINDOWS_CERTIFICATE_PASSWORD` | Its password |

The workflow imports it, then passes its thumbprint, `sha256` and a timestamp server to the Tauri CLI with `--config`. Without the secret the step prints "skipped".

Signing removes the "unknown publisher" label, but SmartScreen also uses download reputation for the publisher and file. A newly signed app may still show the warning until it has built up reputation; do not promise users a warning-free first release on Windows.

Also not covered: signing the standalone `dandipost.exe` and `dandipost-mcp.exe` in the CLI zip.

### Linux

- `.deb` and `.rpm` installed by double-clicking or with `apt`/`dnf` from a file show no signature warning. Users of a package repository (an apt or dnf repository we host) would need the repository's GPG key; there is none yet.
- `.AppImage` needs no installation: the user marks it executable and runs it. Tauri can sign AppImages with GPG (`SIGN`, `SIGN_KEY`, `APPIMAGETOOL_SIGN_PASSPHRASE` environment variables), but desktops do not check that signature, so it adds little for non-technical users.
- Flathub (Flatpak) and the Snap Store are the friendliest routes for non-technical Linux users. Both need a separate manifest and a review; none exists yet. Neither costs money to publish.
- The Linux build runs on Ubuntu 22.04 so the binaries work on distributions with glibc 2.35 or newer. Older distributions are not supported.

### Accounts needed

| For | Account | Cost |
|---|---|---|
| macOS signing and notarisation | Apple Developer Program | Paid annual membership |
| Windows signing | A certificate authority, or an Azure subscription for Microsoft's signing service | Paid (certificate or subscription) |
| Linux `.deb`, `.rpm`, `.AppImage` | None | None |
| Flathub or Snap Store (optional) | Flathub (GitHub sign-in) or Ubuntu One | No fee to publish |
| Updater | None beyond GitHub Releases | None |

Prices change and were not checked for this document; look them up on the vendors' own pages before budgeting.

## Auto-update

Installed copies read `latest.json` on the newest **published** release, download their file from it, check its signature and replace themselves (`apps/desktop/src-tauri/src/updates.rs`; the steps are in `crates/dandipost-core/src/updates`; why it is this way: [the design](superpowers/specs/2026-12-31-auto-update-design.md)).

### Set it up once

Until this is done, releases build as before and don't update themselves.

1. Make the signing key. It is separate from Apple's and Windows' signing.

   ```sh
   cd apps/desktop
   pnpm tauri signer generate -w ~/.tauri/dandipost-updater.key
   ```

   **Back up the key and its password.** Without them, installed copies can never update again. Whoever has both can publish an update that every copy installs.
2. Put the contents of `~/.tauri/dandipost-updater.key.pub` in `scripts/tauri.updater.conf.json`, as `pubkey`, and commit it. The public half is not a secret.
3. Add the repository secrets. `gh` asks for the password, so it stays out of the shell's history:

   ```sh
   gh secret set TAURI_SIGNING_PRIVATE_KEY < ~/.tauri/dandipost-updater.key
   gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD
   ```

Version 0.1.0 has no updater: its users download the next version by hand, once.

### At a release

- With the key set, the builds get `scripts/tauri.updater.conf.json`, which turns the updater on and makes the `.sig` files. The workflow stops at once if the public key is missing.
- The `update-feed` job (`scripts/update-feed.mjs`) then writes `latest.json` once from everything that was signed. It fails if a file was signed with another key than the one the app has, and warns for each kind of computer that has no file, whose people then get no update.
- A draft reaches nobody. Publishing it does, within a day. A release marked as a pre-release is never offered.
- To take a bad release back, publish a higher version. Installed copies never go down.

### What each kind of copy does

| Copy | Update |
|---|---|
| macOS, `/Applications` | Replaces itself. Asks for a password if the folder belongs to someone else |
| Windows, `-setup.exe` | Runs the new installer without questions. A running `dandipost-mcp.exe` is moved aside first (`src-tauri/windows/hooks.nsh`), because an assistant keeps it open |
| Windows, `.msi` | Runs the new installer; Windows asks for permission |
| `.AppImage` | Replaces its own file |
| `.deb`, `.rpm` | Says that there is a new version and opens the download page |
| Built from source, `make package` | Never checks |

### Trying it without a release

Build two versions with a throwaway key and a local feed: a copy of `scripts/tauri.updater.conf.json` with another `version`, `identifier`, `pubkey` and `endpoints` (`http://127.0.0.1:…`, with `"dangerousInsecureTransportProtocol": true`), passed with `--config`. Serve a `latest.json`, and start the older one with `DANDIPOST_DATA_DIR` set to an empty folder and `DANDIPOST_SECRETS=memory`.

### The What's New screen

A big release can show its features once to everyone who updates to it: [apps/desktop/src/whats-new/README.md](../apps/desktop/src/whats-new/README.md).

## Bundling the CLI and MCP server with the app

`release.yml` and `make package` put `dandipost` and `dandipost-mcp` inside the desktop app with Tauri's `bundle.externalBin`, so `dandipost-mcp --print-config` can point assistants at a stable path that is signed together with the app:

1. `node scripts/prepare-sidecars.mjs [target-triple]` builds both programs in release mode and copies them to `target/sidecars/dandipost-<triple>` and `target/sidecars/dandipost-mcp-<triple>` (`.exe` on Windows), the names Tauri expects. On Windows it also builds the Visual C++ runtime into them and stops if a program still needs `VCRUNTIME140.dll`, which a clean Windows does not have. The standalone programs are built the same way.
2. `pnpm tauri build --config ../../scripts/tauri.sidecars.conf.json` merges `externalBin` into the configuration for that build only.

`externalBin` is deliberately kept out of `apps/desktop/src-tauri/tauri.conf.json`: Tauri's build script fails when an external binary is missing, so putting it there would break `cargo test`, `cargo clippy` and `pnpm tauri dev` for anyone who has not built the sidecars first.

Where they end up: next to the app executable (`Dandipost.app/Contents/MacOS/` on macOS, the install folder on Windows, `/usr/bin` for `.deb` and `.rpm`). Settings → Assistants adds `dandipost-mcp` to Claude Code and Codex by that path, and shows the setup text for other assistants.

Installing doesn't put `dandipost` on the user's `PATH`, except with `.deb` and `.rpm` (`/usr/bin`). **Add the dandipost command** in Settings → Assistants does (`crates/dandipost-core/src/terminal_command.rs`, guide: [guides/command-line.md](guides/command-line.md)): a link in `/usr/local/bin` on macOS, the install folder on the user's own `PATH` on Windows. Both point at the installed program, so an update needs nothing. Uninstalling removes neither: the NSIS and MSI uninstallers don't clean the user's `PATH`, so the guide says to click Remove first. An AppImage can't add it. `dandipost-mcp` stays off the `PATH`: assistants start it by its full path.
