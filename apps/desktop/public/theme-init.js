// The colour theme before anything paints (src/lib/theme.ts keeps it up to
// date). A file rather than an inline script, so the Content-Security-Policy
// (src-tauri/tauri.conf.json) can refuse inline scripts. Loaded without
// `async` or `defer` in <head>, so it runs before the first paint.
(function () {
  var pref = null;
  try {
    pref = localStorage.getItem("dandipost.theme");
  } catch (e) {}
  var dark = pref === "dark" || (pref !== "light" && window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches);
  if (dark) document.documentElement.classList.add("dark");
  document.documentElement.style.colorScheme = dark ? "dark" : "light";
  // In the Mac app the window is see-through (src/lib/glass.ts): no ground of the page's own.
  if ("__TAURI_INTERNALS__" in window && /Mac/.test(navigator.userAgent)) document.documentElement.setAttribute("data-glass", "");
  else document.documentElement.style.backgroundColor = dark ? "#0c0c0c" : "#f2f2f2";
})();
