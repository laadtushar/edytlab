// First, so the cascade layers are named in this order (see layers.css).
import "./layers.css";
import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { BrowserSignIn } from "./components/SignInGate";
import { forwardWebviewErrors } from "./lib/crashReports";
import { transportKind } from "./lib/transport";
// The typefaces ship in the bundle (#333): a local-first editor should
// not need the network, or a third party, to draw its own name. Imported
// here rather than from styles.css, where an `@import` lands behind
// Tailwind's expanded rules and is dropped.
import "@fontsource-variable/geist";
import "@fontsource-variable/geist-mono";
import "./styles.css";

// Uncaught errors go to the backend's crash reporter, which sends them only
// if the person turned Send crash reports on (#958).
// The browser build has no local crash reporter (ADR 0013 §8, #1190).
if (transportKind !== "http") forwardWebviewErrors();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {/* The browser build signs in first (ADR 0013 §9 row 10); the desktop has no sign-in. */}
    {transportKind === "http" ? (
      <BrowserSignIn>
        <App />
      </BrowserSignIn>
    ) : (
      <App />
    )}
  </React.StrictMode>,
);
