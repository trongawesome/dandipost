# Multi-device sync: decisions made while building it

The plan is `2026-12-17-multi-device-sync.md`, the design `../specs/2026-12-17-multi-device-sync-design.md`. Each line says what was decided, why, and what it costs if it was wrong. Task numbers are the plan's; "Final" is the review of the whole branch.

## Decisions

### Task 1

- posta_stamp(last, device) is a pure function of the last stamp saved in the database (sync_state.clock) instead of an in-memory HybridClock with observe() — the app, daemon and MCP server share a database but no memory — cost if wrong: one extra small row written per synced change.
- seal/open take a context (kind, id, stamp) bound as AES-GCM associated data — otherwise whoever holds the relay's storage could swap records or replay an old one — cost if wrong: none; a few bytes hashed per record.
- tests were not watched failing before the code existed (the baseline held the build lock); checked by breaking the clock and the seal afterwards: 4 tests failed as they should — cost if wrong: a test that can't fail for a reason not covered by those two breaks.

### Task 2

- the outbox triggers are installed when sync is turned on (and dropped when it is turned off), not by the migration — people without sync keep today's write path, and an old posta-mcp left open during an update only fails where sync is on (spec F) — cost if wrong: turning sync on must queue every existing record, which T11 does anyway.
- a post sent back (Retry, Reschedule, back to draft) starts a new "round" (sync_rounds), instead of the plan's `"reset": true` flag — a flag replayed late could reset a post again; a higher round always wins and the same round only moves forward — cost if wrong: one small row per post ever sent back.
- the device id lives in sync_state, not settings — all of sync's own state in one table — no cost.
- "turned off" and the time slots, own name, own picture and group of a channel are one record (channel_org), what the platform says another — a token refresh here can't undo a rename there — no cost.
- triggers are taken off during a database update and put back in its transaction, and remade at open when their definition changed — a later update that changes a tracked table would otherwise fail for people with sync on — cost if wrong: one extra read at open.
- short links are one record per post, not per link — the link address would otherwise be the record's id, which the relay sees — no cost.
- the core can't turn an old program's failed write into "Restart your assistant" (the old program does the writing; it shows a database error) — the write fails and nothing is lost; the Sync screen and guide will say to restart assistants after an update (T13) — cost if wrong: a less clear message for that one case.

### Task 3

- Tasks 3 and 4 are one module (sync/merge.rs) and one test file (tests/sync_records.rs), one commit — export's shape only makes sense with the rules that read it — no cost.
- the format number is on the envelope, with `seen` (each computer's latest change this version took into account), not in the body — `seen` is what tells a real conflict from a follow-up edit once the earlier edit was already sent — cost if wrong: a few bytes per record.

### Task 4

- a conflict is kept as a previous version also when the losing edit had already been sent (the spec names only unsent edits) — else an edit could vanish silently, an anti-goal — cost if wrong: a few more kept versions.
- "published" beats any other state whatever the round — a Retry made without knowing the post went out would post it twice — cost if wrong: a published post can't be set back by sync (the app never does).
- a sending record carries the text that went out; every computer shows that text, and an unseen edit is kept as a previous version — cost if wrong: larger sending records for sent posts.
- for a group with several channels a late edit is refused only for the channels whose post is out, and taken for the rest — the spec refuses the whole record — cost if wrong: channels of one post differ in text, which the calendar already allows.
- a post that went out survives a deletion by someone who didn't know — cost if wrong: the person deletes it again.
- the same account, tag, group or like rule made on two computers becomes one (the lower id) — the tables forbid two, so applying would fail — cost if wrong: the other one's own name/colour is lost.
- a deleted channel stays deleted even if another computer refreshed its details later — cost if wrong: connect it again.
- records that arrive before what they need wait in sync_waiting and are tried again — pages can split them — cost if wrong: dropped after 30 days.

### Task 5

- the store has a random name (`store`) returned by every call — without it a relay that was removed and set up again looks like "everything was deleted" to a computer doing a full resync — cost if wrong: one extra field.
- a computer isn't sent its own changes unless it asks for a full download (`full: true`); a full download is never answered with "resync" — else page 2 of a full download would ask for a resync forever — cost if wrong: none.
- a push repeated with the same stamp is "accepted" with its old place, not "stale" — a lost answer is not a conflict — cost if wrong: none.
- a page also stops near 1 MB, not only at 200 records — 200 large records would not fit the Worker's memory — cost if wrong: more pages.
- an unregistered or forgotten computer is refused (`unknown_device`) — a removed computer must learn it was removed — cost if wrong: register again.
- one shared key, `syncs`, lists the sync ids for the daily cleaning (every other key carries the sync id) — cost if wrong: none.

### Task 6

- the code is in sync/exchange.rs, not mod.rs — mod.rs stays a list of what the module offers — no cost.
- the relay gets a keyed hash (HMAC, 128 bits) of a record's id and a sealed computer name, not the ids and names themselves — ids like `oauth-app:linkedin`, setting names and "Mark's MacBook" say something; the spec lets the relay see ids — cost if wrong: harder to debug by looking at the relay's storage.
- after 90 days away, an unsent edit follows the ordinary rule (later wins, the other kept); only an edit of something deleted meanwhile is always kept as a previous version — the spec says every unsent edit becomes a previous version, which would throw away later work — cost if wrong: an old laptop's late edit can win, with the other version one click away.
- a relay that was set up again is filled again by every computer, each record with the stamp it had — no edit is lost or invented — cost if wrong: one full upload per computer.
- a removed computer, and one with an older Posta, start no new sends and hand nothing to the relay; a send already under way finishes — cost if wrong: posts wait until it is updated.
- syncing runs with the scheduler only (the app or `posta daemon`); a change made by the CLI or MCP with neither running waits — same as sending — cost if wrong: edits arrive later.

### Task 7

- a file's name in the bucket is a keyed hash of its SHA-256, not the SHA-256 — the plain hash of a known picture would tell Cloudflare which picture it is; still one copy per file — no cost.
- a media record waits in the outbox until its file is in the bucket; everything else syncs meanwhile — otherwise the other computer lists a picture nobody can open — cost if wrong: without a bucket, new pictures don't appear elsewhere (the status says why).
- posts sync with file names, each computer puts its own media folder in front — the plan missed that posts.media holds full paths — no cost.
- when Settings gets another bucket, each computer uploads the files it has again — cost if wrong: one upload of the library.
- a post whose file isn't here yet is tried again, not failed; a file that is nowhere still fails with the known message.

### Task 8

- a claim is for one post on one channel (a thread's replies too), not for a group and its text's version — with versions, an offline edit makes a new version that could be claimed and sent again, and a group has channels sent from different places.
- the relay numbers every claim; a new claim over an old one is only given to a computer that names the old one's number as over (it knows that attempt failed). Retry, Reschedule and "not sent" carry that number between computers — cost if wrong: a post waits for the news of the earlier attempt instead of going out.
- a computer claims right before the platform call, not earlier. So an attempt that never got that far has no claim, and the next sender takes it over; one that did becomes "needs review" once its computer hasn't been seen for 10 minutes. This replaces the plan's "started" flag and /v1/claims/release.
- the sender role is renewed by the pull (sender: true), not by /v1/sender/renew — half the requests.
- "Post now", Retry and "send late post" go out from the computer where the person asked, also when another is the sender — the claim keeps it to one send — otherwise they'd wait up to a minute or two.
- post claims are kept for good (tiny rows); claims of automatic actions 400 days.
- a post the platform itself holds (YouTube, Facebook scheduling) syncs as such, or the other computers would take it for one still to send.
- /v1/hold learns that a workspace is synced from the syncId sent with it — cost if wrong: a computer that never joined could hand over without claims; it has no synced posts to hand over.
- sync_sending_from answers per post, not per group — a group's channels can be sent from different computers.
- sync_claim_auto moves to Task 9, where it is first used (the relay half is here and tested).

### Task 9

- the first computer that reads how a plan ended moves it to a list each computer reads at its own pace (`done`), instead of read marks on the plan — the relay looks at every plan every minute, and a computer that is off for weeks would keep them all there — cost if wrong: none seen.
- a plan this computer can't place yet (another one handed it over) stays unread until a pull says what it is about — cost if wrong: a result shows a minute later.
- a computer is told its own claims too — when the answer to a hold is lost, it otherwise never learns its claim's number and the post could never be sent late from there.
- webhooks are claimed by post, event and attempt, so whichever computer hears the news first tells it, not only the sender (the brief) — news arises where a post was sent; if the relay can't be asked, the webhook is sent anyway (twice is better than never) — cost if wrong: a rare double webhook.
- notices: a computer always tells what it did itself; late posts and channels to reconnect are told by the sender only — cost if wrong: a notice shows on the computer that happens to be the sender.
- the next occurrence of a recurring post gets ids that follow from the series and the time, instead of a claim — a computer that stops right after claiming would lose the occurrence; the same id made twice is one post — cost if wrong: see the deferred minor.
- "also answer while this computer is off" is a synced setting (comment_replies_at_relay), and who answers is what the relay lists, instead of `answerer = device:<id>` — the sender role already says which computer answers — cost if wrong: one more setting.
- a feed's skipped items (more than the limit at once) aren't claimed, only posted ones — up to a hundred requests for nothing; the next sender skips them too.
- with sync on, the sending loop waits at least 5 seconds when a due post is another computer's or waits for the relay (it would ask 20 times a second) — cost if wrong: up to 5 seconds later.

### Task 10

- the tests use the mock-oauth platform (refresh tokens that work once, relay leases) where the brief says a fake X — it behaves like X in both respects — cost if wrong: something particular to X is only seen with a real account.
- a lease is a short permission at the relay (3 minutes at most, free as soon as the new sign-in is shared), not a lasting owner `device:<id>` in relay_leases; sync_take_lease became ask_lease / sync_refreshed / lease_for_relay — a computer that is off would otherwise keep a channel's sign-in from the others — cost if wrong: one or two more requests per renewal.
- /v1/lease/done is a new request, and the relay remembers a computer that may have renewed and never said so (`lost`). A refusal then says "Another computer renewed this channel's sign-in…" and is tried again, instead of asking to reconnect — cost if wrong: a sign-in that is really dead shows that sentence until the person reconnects or that computer comes back.
- the lease is asked for on every platform, not only those whose refresh tokens work once — one rule, and platforms change — cost if wrong: a renewal needs the relay to be reachable when sync is on.
- with sync on, a missing sign-in is waited for ("hasn't reached this computer yet") instead of marking the channel for reconnecting — cost if wrong: a sign-in that is gone everywhere is tried until the retries run out.
- renewing idle sign-ins is done by the sender only.

### Task 11

- the pairing code also holds the relay's data key and the workspace's name — updating the relay from a second computer needs the data key (without it the update would replace it with an empty one, and the relay couldn't open what it holds) — cost if wrong: a longer code.
- join_synced is a method of Workspaces, takes the name of the workspace from the code ("Bakery", or "Bakery 2" when there is one), and refuses a workspace that is already on this computer — cost if wrong: a person renames it.
- sync_turn_on takes the computer's name; sync_turn_on and the join name this computer after its system name when none is given.
- turning on is refused for a moment while a post is being sent (here or at the relay); posts the relay held are taken back and handed over again under a claim — cost if wrong: the person tries again a few minutes later.
- a join that fails removes the new workspace again and tells the relay to forget the computer.

### Task 12

- record names, the sync id and claims stay when the keys change; only the sealing half is new, and the relay's new store id marks the new generation. So nothing can go out twice — cost if wrong: the relay can still tell which names belong together, which it could before
- the relay's clear replaces a separate 'forget device': every other computer comes back with the new code — cost if wrong: one more paste per computer after a loss
- new relay key first, then the clear, then the new sync key; an interrupted removal says so, blocks pairing codes and is done again
- only ids this workspace has known are accepted for a lost computer
- unused files leave the bucket at once on a key change — cost if wrong: a picture deleted shortly before a removal can't be put back
- the others get 'keys were changed' and send nothing until they take a new code, entered where the old one was; unsent edits stay
- added beyond the plan: turning sync off (only when no other computer is listed), renewing with a new code, relay_remove refused while sync is on, relay_forget ends sync here, an older Posta doesn't replace a newer relay, removing this computer is refused when it is the only one or has unsent changes, the Default workspace is emptied and keeps the licence
- a new Cloudflare token is tried with a harmless write (its schedule set to the same value) before it is saved
- the guide also says to renew the bucket's access key and to reconnect the channels; the token steps come before the new pairing code

### Task 13

- one list of all replaced versions, for every kind, each with "Put it back" and "Delete it" (the plan only named posts) — cost if wrong: a longer Settings page.
- an open editor nobody typed in loads a change from another computer by itself; one with changes says so and offers to load it — cost if wrong: a person overwrites the other change (it is kept 30 days).
- the relay's usage estimate counts one hour of steady sending a day per computer — cost if wrong: the estimate is off.
- removing the shown workspace from this computer closes its database and restarts the app.
- new dependency `uqr` for the QR code — cost if wrong: one small package.
- the plan's `pnpm typecheck` doesn't exist; `npx tsc -b` is used.
- tests cover the logic in lib/; the app has no React rendering in its tests, so screens are looked at by hand — cost if wrong: a broken screen isn't noticed by a test.
- commands beyond the plan: sync_computer_name, sync_now, sync_turn_off, the lost-computer ones, sync_fetch_media.
- the CLI can do everything (secrets from stdin or the environment, --yes for what can't be undone, the pairing code printed only by `sync code` and `sync token`); MCP gets status, sync now, the list of replaced versions and putting one back, never the code or a token, and no deleting — cost if wrong: the person does those steps in the app.

### Task 14

- the contract section is 0.29, not 0.27 as in the plan: 0.27 and 0.28 were taken meanwhile.

### Final

- a claimed post whose computer is unseen for 10 minutes or removed becomes needs review, never sent again by itself — it may be out — cost if wrong: the person checks a post that never went out
- changes to platform-held posts made unknowingly are made at the platform by one computer, tried 5 times 5 minutes apart — what is shown must be what goes out — cost if wrong: an edit stays in the replaced versions; a refused deletion or move to draft isn't listed, the post just stays
- an existing relay is refused without --replace / "Replace that relay", also after this workspace forgot its own — cost if wrong: one more click
- forgetting the relay while others sync only warns (names the computers in CLI and MCP), it doesn't turn posts into needs review — it is the way out when the relay is lost — cost if wrong: two computers that both go on alone send every post twice
- the clock is judged by Cloudflare's Date header — cost if wrong: a misleading sentence, nothing else
- (left open by the reviewer): nothing is sent while the relay can't be reached — approved design — cost: posts wait or are late
- (left open by the reviewer): a lost computer keeps the sign-ins and data it had — said in the guide; only the platform can end a sign-in — cost: the person must sign out there
- (left open by the reviewer): an older Posta refuses a newer database — existing behaviour — cost: update that computer
- (left open by the reviewer): real Cloudflare, Windows, Linux and real platform sign-ins untested — stated in STATUS.md — cost: problems found at first real use
- (left open by the reviewer): English texts in 14 languages, two automatic signatures, 30-day clean-up race, comments missed between senders, sealed data left after deleting the last workspace — stand as deferred minors

## Known small problems, not fixed

- two signatures can both be "added automatically" for one channel if set on two offline computers. (Task 4)
- two computers can race on the 30-day clean-up (one adds the same file again in the seconds another deletes it); the file is then missing in the bucket until it is imported again. (Task 7)
- an occurrence of a recurring post made again by a new sender can win over an edit the old sender hadn't sent yet (the edit is kept as a previous version). (Task 9)
- comments made in the minutes between one sender stopping and the next one's first look are not answered (the approved design: they count as seen). (Task 9)
- deleting the last synced workspace leaves its sealed data at the relay and in the bucket (Task 12)
- an older code of the same relay key can put an older Cloudflare token back (Task 12)
- a file missing from the bucket keeps the old key and a "couldn't be synced" notice (Task 12)
- per-server Mastodon registrations of the Default workspace aren't sent when sync is turned on (the other computer registers anew) (Task 12)
- the 128 texts of the sync screens are in English in the other 14 languages (as 340 earlier texts are). (Task 13)
- joining through a relay from before sync says "not signed by your relay" instead of asking for an update (Final)
- suspected: a not-claimed post gets a wrong "updated" time (Final)
- suspected: INSERT OR IGNORE in merging hides unexpected conflicts (Final)
- suspected: keychain writes inside a database write (Final)
- a computer away over 10 minutes that had just given a post to the platform takes the others' "needs review" (Final)
- the guard that keeps relay-held posts out of the vanished-computer check has no test (Final)
