# One workspace on several computers (sync)

## What this is for

You have Dandipost at work and at home, or travel with another laptop. Sync gives each of them the same workspace: the same channels, posts, calendar, media, rules and settings. Edit on whichever computer you are at, also without internet. Your changes reach the others within about a minute when both are online.

Sync goes through your own relay, in your own Cloudflare account. Everything is encrypted on your computer before it leaves, with a key that only your computers have. Cloudflare can't read it, and neither can Dandipost's makers.

## What you'll be able to do

- Connect a channel once and use it on every computer.
- Schedule a post on one computer and let another one, or your relay, send it. Each post goes out once.
- See when two computers changed the same thing: the later change counts, and the other version is kept for 30 days so you can put it back.
- Open a picture or video on a computer that never had it. Dandipost fetches the file from your bucket when you open it, or before a post that uses it.

## What you won't

- Send from two computers at once. One computer sends what your relay can't, and another one takes over about three minutes after the first goes to sleep or offline.
- Send while your relay can't be reached. Dandipost can't tell then whether another computer has already sent the post.
- Edit the same post on two computers at the same moment, letter by letter.
- Give people different rights. Whoever has the pairing code can do everything.
- Share the keys of AI services, or the settings of one computer, such as its theme. Set those on each computer.

## What it costs

Nothing for one person on Cloudflare's free plan. Files count toward R2's free 10 GB.

## Before you start

- A relay (Settings, Computer off). See [relay.md](relay.md).
- A Cloudflare R2 bucket in the same account (Settings, Media hosting). See [storage-bucket.md](storage-bucket.md). If you add it after the relay, choose **Update relay** once.
- The same version of Dandipost on every computer. One with an older version stops syncing until you update it.

## Steps

### On the computer that has your workspace

1. Open **Settings**, **Sync**. Dandipost shows whether your relay and bucket are ready.
2. Give this computer a name, such as "Work", and choose **Turn on sync**.
3. Choose **Add another computer**. Dandipost shows a pairing code.

The code opens your whole workspace, sign-ins included. It is too long to type: copy it and move it with AirDrop, a password manager or a USB stick, or show it as a QR code and scan it with a phone's camera. Don't email it or post it in a chat, and delete it once the other computer has it.

### On the other computer

1. Install Dandipost. On its first screen, or in **Settings**, **Sync**, choose **Join a synced workspace**.
2. Paste the pairing code and give this computer a name.

Dandipost makes a new workspace and fills it. Workspaces that are already on that computer stay as they are.

## Take a computer out

- **On that computer:** choose **Remove this computer**. Dandipost first makes sure the others have everything, then deletes the workspace and its sign-ins there.
- **A computer you don't have any more:** see the next section.
- **Stop syncing:** once only one computer is left, choose **Turn off sync** there. Everything stays on it, and Dandipost deletes what the relay and the bucket hold for sync.

## A lost or stolen computer

That computer keeps the copy it had: posts, pictures and sign-ins. Nobody can reach into it to delete them. What you can do is lock it out of everything new.

1. On a computer you have, open **Settings**, **Sync**, find the lost computer in the list and choose **Remove**. Dandipost gives your relay and your workspace new keys and encrypts everything again. The lost computer can't get anything from the relay or open anything new. Posts that are scheduled still go out, once.
2. Give Dandipost a new Cloudflare token. The lost computer has the old one. Dandipost opens Cloudflare's token page with the permissions filled in; create the token and paste it into Dandipost. Dandipost tries it before saving it.
3. Delete the old token on Cloudflare's [API tokens page](https://dash.cloudflare.com/profile/api-tokens): the older one named "Dandipost Relay". Dandipost shows when it has stopped working.
4. Make a new access key for your bucket ([storage-bucket.md](storage-bucket.md), "Make an access token"), enter it in **Settings**, **Media hosting**, and delete the old one in Cloudflare.
5. Choose **Show the new pairing code** and enter it on each of your other computers, under **Join a synced workspace**. The workspace there stays, with any changes you made meanwhile. Dandipost shows which computers still need the code.
6. Reconnect your channels. The lost computer has their sign-ins, so also sign out other sessions or remove Dandipost's app access on each platform where you can, then choose **Reconnect** in **Channels**.

If Dandipost says that the removal stopped halfway, choose **Remove** again.

## What is where

- **Your relay** holds the encrypted records. It can see how many there are, their size, when they changed and which computer sent them.
- **Your R2 bucket** holds the encrypted pictures and videos in a folder `posta/sync/`. A file nothing uses any more is deleted after 30 days, or at once when a lost computer is removed.
- **Each computer's keychain** holds the sync key.

## When something goes wrong

- **"This workspace's keys were changed on another computer":** a computer was removed as lost. Enter the new pairing code.
- **"This computer's clock is … minutes off":** the relay refuses requests that are more than five minutes off. Set the date and time in the system settings.
- **"This computer was removed from sync":** another computer removed it. Join again with a pairing code to come back.
- **"Update Dandipost on this computer to keep syncing":** another computer has a newer version.
- **"Other computers still sync this workspace":** sync can only be turned off on the last computer. Take the others out first.
- **"The other computers don't have everything from this one yet":** nothing was deleted. Check the internet connection and try again.
