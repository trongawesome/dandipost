// Dandipost's sign-in broker. Not deployed yet: it needs the platform apps'
// secrets (`cf` secrets, see README.md) and a KV namespace for licences.
// Deploy from this folder with `cf deploy .` once both exist.
export default {
  worker: {
    name: "dandipost-broker",
    main: "worker.ts",
    compatibilityDate: "2026-11-13",
    routes: ["dandipost.com/broker/*"],
    vars: { REDIRECT_URI: "https://dandipost.com/oauth/" },
    kv: { LICENCES: "dandipost-broker-licences" },
  },
};
