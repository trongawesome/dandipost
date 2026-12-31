# Dandipost

Dandipost is a desktop app for writing social media posts and scheduling them to be published later. It runs on your own computer for a single person: your posts, media and account sign-ins stay on your machine, and there is no Dandipost account or server. The website is [dandipost.com](https://dandipost.com).

Until December 2026 it was called Posta. A data folder, keychain entry or relay from then keeps its old name and is used as it is.

Dandipost also has a command-line program (`dandipost`) and an MCP server (`dandipost-mcp`) so that AI assistants such as Claude Code, Codex and Cursor can draft and schedule posts for you. Inside the app, an assistant chat does the same with the AI you choose (a signed-in Claude Code, Codex or Gemini CLI, a model on your computer, or your own key); every change waits for you to click Apply. All of Dandipost's AI features are described in [docs/AI.md](docs/AI.md).

## Status

Version 0.1.0 is the first release. Download it from [Releases](https://github.com/trongawesome/dandipost/releases/latest), or build it from source (below). It is early: expect missing features and rough edges.

| Computer | File | Good to know |
|---|---|---|
| Mac with Apple silicon | `Dandipost_0.1.0_aarch64.dmg` | Signed and notarised by Apple. Used every day |
| Mac with Intel | `Dandipost_0.1.0_x64.dmg` | Signed and notarised by Apple. Not tried by a person yet |
| Windows 10 or 11 | `Dandipost_0.1.0_x64-setup.exe` | Not signed: if Windows shows "Windows protected your PC", click **More info**, then **Run anyway**. Not tried by a person yet |
| Linux | `.deb`, `.rpm` or `.AppImage` | Not tried by a person yet |

There is no automatic update yet: to update, download the new version and install it over the old one. Your posts and channels stay.

Ten platforms have code in Dandipost:

| Platform | How you connect it |
|---|---|
| X | Your own X developer app, then sign in |
| LinkedIn | Your own LinkedIn developer app, then sign in |
| Facebook Pages | Your own Meta developer app, then sign in and choose Pages |
| Instagram | Your own Meta developer app, then sign in and choose accounts: through a Facebook Page, or without one (Unified login). Photos need a storage bucket |
| Threads | Your own Meta developer app, then sign in. Photos and videos need a storage bucket |
| TikTok | Your own TikTok developer app, then sign in. Photos need a storage bucket |
| YouTube | Your own Google app, then sign in |
| Pinterest | Your own Pinterest developer app (Pinterest has to approve it), then sign in |
| Bluesky | Your handle and an app password |
| Mastodon | Your server's address and an access token |

Every platform is tested against stand-in servers that imitate its documented API. Facebook Pages, Instagram, Threads, LinkedIn, X and TikTok have also published real posts from real accounts (by hand, December 2026); YouTube, Pinterest, Bluesky and Mastodon haven't been tried live yet, so expect problems the first time you use one of those. A one-page summary of what's built and tested is in [`docs/STATUS.md`](docs/STATUS.md). Per-platform state, limits and what is still missing are in [`docs/PLATFORM-STATUS.md`](docs/PLATFORM-STATUS.md). Step-by-step setup for each platform is in [`docs/guides/`](docs/guides/).

Other things to know:

- Posts are only published while something on your computer is running Dandipost's scheduler: the desktop app, or `dandipost daemon`. If your computer is off or asleep at the scheduled time, the post goes out when Dandipost next runs; a post more than 10 minutes late waits for you to send or skip it. The exception is a post you let your own relay send ([docs/guides/relay.md](docs/guides/relay.md)):

  | Platform | The relay sends it while your computer is off |
  |---|---|
  | Instagram, Threads | Yes, with pictures, video and carousels (files from your R2 media bucket) |
  | X | Text and pictures up to 5 MB; not video or GIFs |
  | Bluesky | Text, mentions and pictures; not video or GIFs |
  | Mastodon | Threads, with pictures and video (single posts are held by Mastodon itself) |
  | Facebook | Held by Facebook itself |
  | YouTube | Held by YouTube itself, once Dandipost has uploaded the video |
  | Pinterest | Pictures, carousels, and videos up to 40 MB |
  | LinkedIn | Text posts; not pictures, video, documents or links |
  | TikTok | Videos; photo posts if your media bucket's own domain is verified with TikTok |
- The same workspace can be on several of your computers (Settings → Sync). It goes through your own relay and a Cloudflare R2 bucket, encrypted with a key only your computers have, and each post still goes out once. This is new; so far it has run between two Macs.
- On Linux, account sign-ins are kept by the Secret Service (GNOME Keyring, KWallet or another provider), which must be installed and running. The Linux version is built and tested automatically, but no person has tried it yet.

## Build and run from source

You need:

- **Rust** (1.90 or newer), installed with [rustup](https://rustup.rs). The repository's `rust-toolchain.toml` picks the right toolchain and installs `rustfmt` and `clippy`.
- **Node.js 22** and **pnpm** (`npm install -g pnpm`, or see [pnpm.io](https://pnpm.io/installation)).
- The system packages Tauri needs on your operating system:

**macOS**

```sh
xcode-select --install
```

**Windows**

- Microsoft C++ Build Tools, with the "Desktop development with C++" workload ([download](https://visualstudio.microsoft.com/visual-cpp-build-tools/)).
- Microsoft Edge WebView2. It is already part of Windows 10 (version 1803 and later) and Windows 11.
- When rustup asks, use the default MSVC toolchain (`x86_64-pc-windows-msvc`).

**Linux (Debian, Ubuntu)**

```sh
sudo apt update
sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev \
  libssl-dev libayatana-appindicator3-dev librsvg2-dev
```

**Linux (Fedora)**

```sh
sudo dnf check-update
sudo dnf install webkit2gtk4.1-devel openssl-devel curl wget file libappindicator-gtk3-devel \
  librsvg2-devel libxdo-devel
sudo dnf group install "c-development"
```

**Linux (Arch)**

```sh
sudo pacman -Syu
sudo pacman -S --needed webkit2gtk-4.1 base-devel curl wget file openssl appmenu-gtk-module \
  libappindicator-gtk3 librsvg xdotool
```

For other distributions see Tauri's [prerequisites page](https://v2.tauri.app/start/prerequisites/).

### Run the desktop app

```sh
git clone <repository-url> dandipost
cd dandipost/apps/desktop
pnpm install
pnpm tauri dev
```

The first build takes several minutes. To make installers for your own system instead (a `.app` and `.dmg` on macOS, `.msi` and `.exe` on Windows, `.deb`, `.rpm` and `.AppImage` on Linux):

```sh
cd apps/desktop
pnpm tauri build
```

The installers are written to `target/release/bundle/`. They are not code-signed, so macOS and Windows will warn when you open them on another computer.

If you have `make`, the same commands are available from the repository root: `make dev`, `make package`, `make build`, `make test`, `make lint` (run `make help` for the list). `make package` also puts the `dandipost` and `dandipost-mcp` programs inside the app.

### Build the command-line programs

```sh
cargo build --release -p dandipost-cli -p dandipost-mcp
```

This produces `target/release/dandipost` and `target/release/dandipost-mcp` (with `.exe` on Windows). Copy them somewhere on your `PATH` if you want to run them by name. With the desktop app installed you don't need this step for `dandipost`: see below.

## Using the command line

`dandipost` works on the same data as the desktop app, and comes inside it. To run it by name, open **Settings → Assistants** in the app and click **Add the dandipost command**, then open a new terminal window. Details, and what to do when something else is called `dandipost`: [docs/guides/command-line.md](docs/guides/command-line.md).

```sh
# Which platforms are available, and what each needs to connect
dandipost providers

# Connect a Bluesky account (create an app password in Bluesky under
# Settings > Privacy and security > App passwords)
dandipost channels add bluesky \
  --field service=https://bsky.social \
  --field identifier=you.bsky.social \
  --field password=xxxx-xxxx-xxxx-xxxx

# Connect a Mastodon account
dandipost channels add mastodon \
  --field instanceUrl=https://mastodon.social \
  --field accessToken=...

# List channels and their ids
dandipost channels list

# Schedule a post (time in RFC 3339 format), publish one now, or save a draft
dandipost post create --channel <channel-id> --text "Hello" --at 2026-12-24T09:00:00+01:00
dandipost post create --channel <channel-id> --text "Hello" --media photo.jpg --now
dandipost post create --channel <channel-id> --text "Hello" --draft

# Some platforms need more than text: YouTube a title, Pinterest a board.
# List a channel's fields, and the choices of one (your boards)
dandipost channels settings <channel-id>
dandipost channels settings <channel-id> board

# Give them with --set. A field goes to every channel that has it; for one
# channel only, write <channel-id>:title="..."
dandipost post create --channel <youtube-id> --text "Recipe below" --media cake.mp4 \
  --set title="Lemon cake" --set madeForKids=no --set privacy=private \
  --at 2026-12-24T09:00:00+01:00

# A video's cover: add both files, then create the post with the video's id
dandipost media add cake.mp4
dandipost media add cover.png
dandipost media details <video-id> --cover <picture-id>

# Every problem a post would have, without saving it (same options as create)
dandipost post check --channel <channel-id> --text "Hello" --media photo.jpg

# Read a post in full, and change one that has not been sent
dandipost post show <post-id>
dandipost post edit <post-id> --set title="Lemon drizzle cake" --at 2026-12-25T09:00:00+01:00
dandipost post delete <post-id>

# See what is scheduled, and the scheduler's state
dandipost post list --status scheduled
dandipost status

# Is there a new version? The app installs it (Settings > General > Updates)
dandipost updates check

# Does a new terminal find this copy of dandipost? Add it, or remove it
dandipost command status

# Posts that were missed by more than the catch-up window
dandipost post late
dandipost post resolve <post-id> send     # or: skip (turns it back into a draft)

# Publish while this computer is off: a relay in your own Cloudflare account
# (see docs/guides/relay.md; the token is read from stdin, never a flag)
dandipost relay guide
pbpaste | dandipost relay setup --token-from-stdin
dandipost relay status

# Publish scheduled posts without the desktop app, until Ctrl-C
dandipost daemon
```

Scripts and AI agents can use all of this: every command accepts `--json` for machine-readable output and `--data-dir <folder>` to use a different data folder. Run `dandipost <command> --help` for details.

## Connecting an AI assistant (MCP)

`dandipost-mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server that talks to the assistant over standard input and output. It works on the same data as the desktop app. The assistant can draft, check, schedule, edit, reschedule and delete posts; it never publishes by itself. Posts are only sent while the desktop app or `dandipost daemon` is running, and tool results say when neither is.

It has 49 tools: channels and platform rules, checking, creating, editing, copying and deleting posts, finding and fixing failed or late posts, recurring posts, media (import, download, describe, choose a video's cover, make pictures with your own image AI), statistics, your library, automation rules and the relay. The full list, with which ones need confirmation, is in [docs/guides/mcp.md](docs/guides/mcp.md). The desktop app runs the same server for its own assistant ([docs/guides/assistant.md](docs/guides/assistant.md)).

Rules the server enforces:

- Times must carry a timezone offset (`2026-12-24T09:00:00+01:00` or `2026-12-24T08:00:00Z`). A time without one is rejected, and the error suggests the same time in your computer's timezone.
- A call that publishes now or within 15 minutes, changes a post that is about to go out, sends a failed, needs-review or late post again, deletes anything, or creates or changes something that posts by itself (a recurring post, a plug rule) is refused the first time, with a one-time `confirmationToken` and a sentence saying exactly what would happen. The assistant should show you that and call again with the token only after you agree. The token works once, for 5 minutes, and only for that exact call. This cannot prove you agreed (the assistant holds the token); it makes each such step a second, deliberate call that you can see.
- `import_media` reads only files in your home folder, not in hidden folders (names starting with a dot) and not in Dandipost's own data folder; images up to 50 MB and videos up to 1 GB, regular files only. To let it read another folder, add `--allow-import-from <folder>` (repeatable) to the server's command.
- Connecting accounts, signing in to platforms and setting up a storage bucket are only possible in the desktop app. The server never returns credentials.
- Setting up the relay (publishing while your computer is off, [docs/guides/relay.md](docs/guides/relay.md)): the assistant can walk you through it with `relay_setup_guide` and check it with `relay_check`, but it never sees the Cloudflare token. You paste the token into the app (Settings, Computer off), or run `dandipost relay setup --token-from-stdin` in your own terminal.

Build it (see above), then ask it for the exact setup for your assistant. It prints commands that contain the full path to the program you ran:

```sh
dandipost-mcp --print-config claude    # Claude Code
dandipost-mcp --print-config codex     # Codex
dandipost-mcp --print-config cursor    # Cursor
```

Example output, for a copy at `/usr/local/bin/dandipost-mcp`:

**Claude Code**

```text
# Register Dandipost with Claude Code (available in every project):
claude mcp add --scope user --transport stdio dandipost -- /usr/local/bin/dandipost-mcp

# Or, for one project only, put this in .mcp.json at the project root:
{
  "mcpServers": {
    "dandipost": {
      "args": [],
      "command": "/usr/local/bin/dandipost-mcp",
      "type": "stdio"
    }
  }
}
```

**Codex**

```text
# Register Dandipost with Codex:
codex mcp add dandipost -- /usr/local/bin/dandipost-mcp

# Or add this to ~/.codex/config.toml:
[mcp_servers.dandipost]
command = "/usr/local/bin/dandipost-mcp"
args = []
```

**Cursor**

```text
# Add this to ~/.cursor/mcp.json (all projects) or .cursor/mcp.json (one project).
# If the file already has an "mcpServers" object, add the "dandipost" entry to it.
{
  "mcpServers": {
    "dandipost": {
      "args": [],
      "command": "/usr/local/bin/dandipost-mcp",
      "type": "stdio"
    }
  }
}
```

If you set `DANDIPOST_DATA_DIR` before running `--print-config`, the printed setup passes the same folder to the server.

Each MCP server works in one workspace: the current one, or the one named with `--workspace`. To let an assistant reach several workspaces, register one server per workspace: `dandipost-mcp --print-config claude --workspace "Client A"` prints the setup for a server named `dandipost-client-a`.

## Where your data is stored

Everything is kept in one folder on your computer:

| System | Folder |
|---|---|
| macOS | `~/Library/Application Support/dandipost` |
| Windows | `%APPDATA%\dandipost` |
| Linux | `$XDG_DATA_HOME/dandipost`, usually `~/.local/share/dandipost` |

It holds `dandipost.db` (an SQLite database with your channels, posts and schedule) and `media/` (copies of the images you attach). To use another folder, set the environment variable `DANDIPOST_DATA_DIR` or pass `--data-dir` to `dandipost`.

That folder is the **Default workspace**. Other workspaces (Settings → Workspaces, or `dandipost workspaces create`) each get their own folder under `workspaces/` in it, with their own database and media, and `workspaces.json` lists them. `dandipost --workspace "Client A" …` works in one of them for a single command; `dandipost workspaces use "Client A"` makes it the current one.

Passwords and tokens for your accounts are not in that folder. They are stored in the operating system's credential store under the service name `dandipost` (`dandipost.workspace.<id>` for workspaces other than Default): the Keychain on macOS, Credential Manager on Windows, and the Secret Service on Linux (GNOME Keyring, KWallet or similar; untested, see above). For testing or headless machines, `DANDIPOST_SECRETS=file` stores them in `secrets.json` in the data folder instead (readable only by your user on macOS and Linux), and `DANDIPOST_SECRETS=memory` keeps them only until the program exits.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). How the project is tested is described in [docs/TESTING.md](docs/TESTING.md), and how releases are made in [docs/RELEASING.md](docs/RELEASING.md).

## Licence

Dandipost is free software, licensed under the GNU Affero General Public License version 3 only (AGPL-3.0-only). See [LICENSE](LICENSE).

Parts of Dandipost's behaviour are derived from [Postiz](https://github.com/gitroomhq/postiz-app), which is also AGPL-3.0. Dandipost is an independent project and is not affiliated with or endorsed by Postiz. See [NOTICE](NOTICE).
