// Writes latest.json, the feed installed copies of Dandipost read, from the
// files on a GitHub release and their .sig files.
//
//   node scripts/update-feed.mjs v0.2.0        uploads it to that release
//   node scripts/update-feed.mjs --check-key   stops unless the public key is set
//
// Needs `gh`, signed in. tauri-action can write the feed too, but its four
// builds overwrite each other's, and its addresses are GitHub's API, which
// stops answering after 60 requests an hour from one network.

import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const DOWNLOADS = "https://github.com/trongawesome/dandipost/releases/download";

/** Which file each kind of computer gets. The updater asks for the installer it came with first, then for the plain name. */
const PLATFORMS = {
  "darwin-aarch64": /_aarch64\.app\.tar\.gz$/,
  "darwin-x86_64": /_x64\.app\.tar\.gz$/,
  "windows-x86_64": /_x64-setup\.exe$/,
  "windows-x86_64-nsis": /_x64-setup\.exe$/,
  "windows-x86_64-msi": /_x64_[\w-]+\.msi$/,
  "linux-x86_64": /_amd64\.AppImage$/,
};

/** The id of the key in a public key or a signature, as Tauri writes them (base64 around minisign's text). */
export function keyId(encoded) {
  const [, line] = Buffer.from(encoded.trim(), "base64").toString("utf8").split("\n");
  const bytes = Buffer.from(line ?? "", "base64");
  if (bytes.length < 10) throw new Error("not a minisign key or signature");
  return bytes.subarray(2, 10).toString("hex");
}

/** The feed for `tag`, and the platforms it has nothing for. `signatures` maps a release's file name to its .sig. */
export function buildFeed({ tag, signatures, pubkey, date }) {
  const platforms = {};
  const missing = [];
  for (const [platform, pattern] of Object.entries(PLATFORMS)) {
    const files = Object.keys(signatures).filter((name) => pattern.test(name));
    if (files.length > 1) throw new Error(`${platform}: more than one file (${files.join(", ")})`);
    if (!files.length) {
      missing.push(platform);
      continue;
    }
    const signature = signatures[files[0]].trim();
    // Every installed copy would refuse the update.
    if (keyId(signature) !== keyId(pubkey)) throw new Error(`${files[0]} was signed with a key that isn't the one in scripts/tauri.updater.conf.json`);
    platforms[platform] = { signature, url: `${DOWNLOADS}/${tag}/${encodeURIComponent(files[0])}` };
  }
  return { feed: { version: tag.replace(/^v/, ""), pub_date: date, platforms }, missing };
}

function publicKey() {
  const { pubkey } = JSON.parse(readFileSync(new URL("tauri.updater.conf.json", import.meta.url), "utf8")).plugins.updater;
  if (!pubkey) throw new Error("scripts/tauri.updater.conf.json has no public key (docs/RELEASING.md, Auto-update)");
  keyId(pubkey);
  return pubkey;
}

function main(arg) {
  const pubkey = publicKey();
  if (arg === "--check-key") return;
  if (!/^v\d/.test(arg ?? "")) throw new Error("usage: node scripts/update-feed.mjs <tag>");
  const gh = (...args) => execFileSync("gh", args, { stdio: "inherit" });
  const dir = mkdtempSync(join(tmpdir(), "dandipost-feed-"));
  gh("release", "download", arg, "--pattern", "*.sig", "--dir", dir);
  const signatures = Object.fromEntries(readdirSync(dir).map((f) => [f.replace(/\.sig$/, ""), readFileSync(join(dir, f), "utf8")]));
  const { feed, missing } = buildFeed({ tag: arg, signatures, pubkey, date: new Date().toISOString() });
  for (const platform of missing) console.log(`::warning::No update for ${platform}: this release has no signed file for it.`);
  const file = join(dir, "latest.json");
  writeFileSync(file, JSON.stringify(feed, null, 2));
  gh("release", "upload", arg, file, "--clobber");
  console.log(`latest.json: ${feed.version} for ${Object.keys(feed.platforms).join(", ")}`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv[2]);
  } catch (e) {
    console.error(`::error::${e.message}`);
    process.exit(1);
  }
}
