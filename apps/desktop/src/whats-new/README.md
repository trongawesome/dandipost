# The What's New screen

What's new, shown once to people who update to a big release: a list on one side, and each feature's clip on the other. Someone new to Dandipost never sees it. Most releases have no page, and then nothing shows.

The owner approves every page's words and clips before they are committed.

## Making a page

Add a folder named after the release, with `page.json` and its clips, and delete the previous release's folder: only one ships.

```
src/whats-new/0.2.0/page.json
src/whats-new/0.2.0/calendar.mp4
src/whats-new/0.2.0/library.mp4
src/whats-new/0.2.0/replies.mp4
```

```json
{
  "features": [
    { "icon": "calendar", "clip": "calendar.mp4" },
    { "icon": "image", "clip": "library.mp4" },
    { "icon": "chat", "clip": "replies.mp4" }
  ],
  "words": {
    "en": {
      "title": "Welcome to Dandipost 0.2",
      "summary": "One line about the release.",
      "features": [
        { "name": "A name", "text": "What it does for you, in up to three short lines." },
        { "name": "A name", "text": "..." },
        { "name": "A name", "text": "..." }
      ]
    },
    "de": { "...": "the same, for each of the 15 languages" }
  }
}
```

3 to 5 features, in the order they play. The icons to choose from are in `src/lib/whatsNewPages.ts`.

## Clips

1080 × 1080 pixels, 3 to 8 seconds, no sound, 6 MB for the whole page. This makes one from any video: 6 seconds from 0:02, the middle square.

```sh
ffmpeg -ss 2 -t 6 -i input.mov -an -vf "crop='min(iw,ih)':'min(iw,ih)',scale=1080:1080,fps=30" \
  -c:v libx264 -preset slow -crf 23 -pix_fmt yuv420p -movflags +faststart calendar.mp4
```

## Checking it

`pnpm test` names anything wrong with the page. To see it, run `pnpm dev`, open http://localhost:1420, and in the browser's console: `localStorage["dandipost.mock.whatsNew"] = "1"`, then reload.
