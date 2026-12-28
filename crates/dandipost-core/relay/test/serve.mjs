// Serves the real relay Worker (worker.js) over HTTP on 127.0.0.1 for the
// Rust end-to-end test (crates/dandipost-core/tests/relay_e2e.rs), with the
// fake Durable Object storage of fakes.mjs and the real network.
//
//   POSTA_RELAY_AUTH_KEY=... POSTA_RELAY_DATA_KEY=... node serve.mjs
//
// Prints "PORT <n>" when ready. Test controls (not part of the Worker):
//   POST /__time {"ms": n}   the Worker's clock
//   POST /__run               one cron run, answered when it is done
//   POST /__stall {"path", "device"}  requests of that computer to the
//                             path wait (it fell asleep while asking), until
//                             the next /__stall. With "lost": true they are
//                             done, and only the answer never arrives;
//                             with "fail": true they get a 503
//   PUT /__bucket/<key>       puts an object in the bound bucket (the
//                             desktop's S3 upload to the same R2 bucket)
//   DELETE /__bucket/<key>    deletes it
//   GET /__bucket             the keys in the bucket, as JSON
//   GET /__bucket/<key>       an object's bytes
//   GET /__storage            everything the relay has stored, as JSON
//   /__cf/...                 Cloudflare's API as Dandipost uses it, for the
//                             account "acc". Uploading the Worker starts it
//                             again with the keys that came with it
//   POST /__cloudflare {"tokens": {token: "edit" | "read"}, "refuseUploads",
//                             "version"}  which tokens work and what they
//                             may; whether deploying fails; the version the
//                             relay says it is
import { createServer } from "node:http";

import worker, { PostaRelay, hooks } from "../worker.js";
import { FakeBucket, FakeStorage } from "./fakes.mjs";

let now = Date.now();
hooks.now = () => now;
hooks.sleep = async () => {};

const env = {
  POSTA_RELAY_AUTH_KEY: process.env.POSTA_RELAY_AUTH_KEY,
  POSTA_RELAY_DATA_KEY: process.env.POSTA_RELAY_DATA_KEY,
  MEDIA: new FakeBucket({}),
};
const storage = new FakeStorage();
let relay = new PostaRelay({ storage }, env);
env.RELAY = { idFromName: () => "dandipost", get: () => relay };

let cloudflare = { tokens: { "cloudflare-token": "edit" } };

/** One request to Cloudflare's API: [status, result or error]. */
async function cloudflareApi(req, body) {
  const path = req.url.slice("/__cf".length).split("?")[0];
  const may = cloudflare.tokens[(req.headers.authorization || "").replace("Bearer ", "")];
  if (!may) return [401, { code: 1000, message: "Invalid API Token" }];
  if (path === "/user/tokens/verify") return [200, { status: "active" }];
  if (path === "/accounts") return [200, [{ id: "acc", name: "Test account" }]];
  const script = "/accounts/acc/workers/scripts/dandipost-relay";
  if (!path.startsWith(script)) return [404, { code: 7003, message: "No route for that URI" }];
  if (req.method === "GET") return [200, { bindings: [] }];
  if (may !== "edit") return [403, { code: 10000, message: "Authentication error" }];
  if (path === script && req.method === "PUT") {
    if (cloudflare.refuseUploads) return [500, { code: 10001, message: "Try again" }];
    const form = await new Request("http://cf.test/", { method: "PUT", headers: { "content-type": req.headers["content-type"] }, body }).formData();
    const metadata = form.get("metadata");
    const { bindings } = JSON.parse(typeof metadata === "string" ? metadata : await metadata.text());
    for (const b of bindings) if (b.type === "secret_text") env[b.name] = b.text;
    relay = new PostaRelay({ storage }, env);
  }
  return [200, null];
}

let stalled = {};
let waiting = [];

async function readBody(req) {
  const chunks = [];
  for await (const c of req) chunks.push(c);
  return Buffer.concat(chunks);
}

const ping = PostaRelay.prototype.ping;
PostaRelay.prototype.ping = async function () {
  const said = await ping.call(this);
  return cloudflare.version ? { ...said, version: cloudflare.version } : said;
};

const server = createServer(async (req, res) => {
  try {
    const body = await readBody(req);
    if (req.url === "/__time") {
      now = JSON.parse(body.toString()).ms;
      res.writeHead(204).end();
      return;
    }
    if (req.url === "/__stall") {
      stalled = JSON.parse(body.toString());
      for (const go of waiting.splice(0)) go();
      res.writeHead(204).end();
      return;
    }
    if (req.url === "/__cloudflare") {
      cloudflare = { ...cloudflare, ...JSON.parse(body.toString()) };
      res.writeHead(204).end();
      return;
    }
    if (req.url.startsWith("/__cf/")) {
      const [status, out] = await cloudflareApi(req, body);
      const answer = status === 200 ? { success: true, errors: [], result: out } : { success: false, errors: [out], result: null };
      res.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(answer));
      return;
    }
    if (req.url === "/__storage") {
      res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify([...storage.map]));
      return;
    }
    if (req.url.startsWith("/__bucket")) {
      const key = decodeURIComponent(req.url.slice("/__bucket/".length));
      if (req.method === "PUT") await env.MEDIA.put(key, new Uint8Array(body), { httpMetadata: { contentType: req.headers["content-type"] } });
      else if (req.method === "DELETE") await env.MEDIA.delete(key);
      else if (key) {
        const o = env.MEDIA.objects[key];
        if (o) res.writeHead(200).end(Buffer.from(o.bytes));
        else res.writeHead(404).end();
        return;
      } else {
        res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(Object.keys(env.MEDIA.objects)));
        return;
      }
      res.writeHead(204).end();
      return;
    }
    if (req.url === "/__run") {
      await worker.scheduled({}, env, { waitUntil() {} });
      res.writeHead(204).end();
      return;
    }
    const stall = req.url === stalled.path && JSON.parse(body.toString()).deviceId === stalled.device;
    if (stall && stalled.fail) {
      res.writeHead(503).end();
      return;
    }
    if (stall && !stalled.lost) await new Promise((go) => waiting.push(go));
    const headers = new Headers();
    for (const [k, v] of Object.entries(req.headers)) if (typeof v === "string") headers.set(k, v);
    const init = { method: req.method, headers };
    if (req.method !== "GET" && req.method !== "HEAD") init.body = body;
    const resp = await worker.fetch(new Request(`http://relay.test${req.url}`, init), env);
    const out = Buffer.from(await resp.arrayBuffer());
    if (stall && stalled.lost) {
      req.socket.destroy();
      return;
    }
    const h = {};
    resp.headers.forEach((v, k) => (h[k] = v));
    // Cloudflare says what time it is on every answer.
    h.date = new Date(now).toUTCString();
    res.writeHead(resp.status, h).end(out);
  } catch (e) {
    res.writeHead(500).end(String(e && e.stack));
  }
});

server.listen(0, "127.0.0.1", () => {
  process.stdout.write(`PORT ${server.address().port}\n`);
});
// Ends with the test that started it.
process.stdin.on("end", () => process.exit(0));
process.stdin.resume();
