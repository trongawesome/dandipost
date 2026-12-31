# Auto-update and the What's New screen

2026-12-31. The owner asked for Zoomar's update flow (their other Mac app, on Sparkle) in Dandipost, "the GitHub way", with Zoomar's interface: the alert with a progress bar, and after a big update a screen that shows the features.

## Goals

- People get new versions without going to a website, and always know what is happening when they ask.
- Nothing interrupts: Dandipost never opens a window about updates by itself, and never cuts a post off that is being sent.
- Nothing to host: releases, files and feed are on GitHub.

Not goals: update channels (beta), delta updates, updating the standalone command-line archives, our own apt or dnf repository.

## Approaches

| | Trade-off |
|---|---|
| **Tauri's updater plugin, feed on GitHub Releases, Zoomar's flow on top** (chosen) | One mechanism on macOS, Windows and AppImage, with signatures. The flow and the interface are ours |
| Sparkle on macOS, something else elsewhere | Closest to Zoomar, but two or three mechanisms, and an Objective-C framework inside a Tauri app |
| Only tell people, and open the download page | Little work, but every update stays manual. Kept for the copies that can't replace themselves |

## The flow

`UpdateFlow` in `dandipost-core` is the only place that decides. Results and clicks go in as events, one status comes out, and everything that shows an update draws that status.

- Checks 15 seconds after the start when the last answer is a day old, then daily while the app runs, and when asked. *Update automatically* off: only when asked.
- What is found downloads quietly. The rail shows a ring that fills, then a dot until someone looks.
- The alert opens only from the rail or the menu (**Check for Updates…**: the app menu on a Mac, the tray elsewhere). Later and Hide close the alert and change nothing else.
- A ready update installs when the person quits, and doesn't open Dandipost again; or on **Restart now**, which does. Restart now waits while a post is being sent, and asks first when a post is open in the editor.
- Failures of what nobody asked for are only logged. The next hourly look tries again.

### Different from Zoomar

- **No restart by itself while nobody is there.** Zoomar restarts unseen. Dandipost sends posts at their time and may have an unsaved one open.
- A Linux package (`.deb`, `.rpm`), a copy run from a disk image and any copy that can't be written to can't replace themselves: the alert says that there is a version and opens the download page.
- Where the system asks for a password or permission (another account's Mac folder, `.msi`), Restart now installs and quitting doesn't: nobody expects a question then.
- The alert is a card in the window, by the rail, instead of a window of its own.

## Safety

- Each file is signed with a key only the owner has; the app has the public half and refuses anything else. The signature also carries the version (`requireSignedVersion`), so an old release can't be offered as a new one.
- Only release builds have the updater settings (`scripts/tauri.updater.conf.json`). A copy built from source never checks and says so in Settings.
- The feed uses plain download addresses, not GitHub's API, which stops answering after 60 requests an hour from one network.

## The What's New screen

Zoomar's: a list whose open row says what the feature does over a line that fills as its clip plays, and the square clip beside it. Each clip leads to the next.

- Once, only to people who updated past that version; never to someone new, never over another dialog, and not until the window is in front.
- **What's New** in the menu opens it again (the app menu on a Mac, the tray elsewhere). A version without a page has no such item.
- Most releases have none. A page is a folder in `apps/desktop/src/whats-new` with its clips and its words in all 15 languages; the tests check it. The owner approves the words and clips.
- In Dandipost's own type and colours. Zoomar's capitals are Zoomar's.
