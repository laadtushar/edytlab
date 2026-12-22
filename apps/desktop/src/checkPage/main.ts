/**
 * The bot-check page's entry (`check/index.html`). See `checkPage.ts`.
 */

import "./check.css";

import { startCheckPage, TURNSTILE_SCRIPT, type Turnstile } from "./checkPage";

declare global {
  interface Window {
    turnstile?: Turnstile;
    edytlabCheckLoaded?: () => void;
  }
}

const siteKey = import.meta.env.VITE_TURNSTILE_SITE_KEY ?? "";
const appOrigin = import.meta.env.VITE_APP_ORIGIN ?? "";
const container = document.getElementById("check");

if (siteKey && appOrigin && container && window.parent !== window) {
  window.edytlabCheckLoaded = () => {
    if (!window.turnstile) return;
    startCheckPage({
      siteKey,
      appOrigin,
      container,
      parent: window.parent,
      self: window,
      turnstile: window.turnstile,
    });
  };
  const script = document.createElement("script");
  script.src = TURNSTILE_SCRIPT;
  script.async = true;
  script.onerror = () =>
    window.parent.postMessage({ type: "error", code: "200500" }, appOrigin);
  document.head.appendChild(script);
}
