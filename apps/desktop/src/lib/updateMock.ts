// The browser preview's updates: a check finds 0.2.0 and downloads it in a
// few seconds. To hold one state for a look at it, put its UpdateView parts in
// localStorage["dandipost.mock.update"], such as
// {"status":{"state":"ready","version":"0.2.0"}}.

import type { UpdateView } from "./updateTypes";

const SIZE = 34_600_000;
let listener: ((v: UpdateView) => void) | null = null;

let view: UpdateView = { supported: true, current: "0.1.0", automatic: true, lastCheckedAt: new Date(Date.now() - 2 * 3600e3).toISOString(), access: "free", unseen: false, status: { state: "idle" } };
try {
  view = { ...view, ...(JSON.parse(localStorage.getItem("dandipost.mock.update") ?? "{}") as Partial<UpdateView>) };
} catch {
  // The plain one.
}

const change = (v: Partial<UpdateView>) => {
  view = { ...view, ...v };
  listener?.(view);
};
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function run() {
  const version = "0.2.0";
  change({ status: { state: "checking" } });
  await wait(1200);
  for (let i = 0; i <= 24; i++) {
    const received = Math.round((SIZE * i) / 24);
    change({ status: { state: "downloading", version, progress: { received, total: SIZE, secondsLeft: i < 6 ? null : (24 - i) / 2 } } });
    await wait(250);
  }
  change({ status: { state: "preparing", version } });
  await wait(600);
  change({ status: { state: "ready", version }, unseen: true });
}

export const onMockUpdate = (cb: (v: UpdateView) => void) => {
  listener = cb;
};

export const updateMock = {
  async update_status(): Promise<UpdateView> {
    return view;
  },
  async update_check(): Promise<UpdateView> {
    if (["idle", "upToDate", "failed"].includes(view.status.state)) void run();
    return view;
  },
  async update_seen(): Promise<UpdateView> {
    if (view.unseen) change({ unseen: false });
    return view;
  },
  async update_restart(): Promise<UpdateView> {
    if (view.status.state === "ready") {
      change({ status: { state: "installing", version: view.status.version } });
      setTimeout(() => location.reload(), 1500);
    }
    return view;
  },
  async set_update_automatic(args: { on: boolean }): Promise<UpdateView> {
    change({ automatic: args.on });
    return view;
  },
};
