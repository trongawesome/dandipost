// Static site for Dandipost. Deploy from this folder with `cf deploy .`
export default {
  worker: {
    name: "dandipost-site",
    compatibilityDate: "2026-11-13",
    domains: ["dandipost.com"],
  },
};
