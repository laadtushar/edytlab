/**
 * BotCheck — the frame that holds Cloudflare Turnstile on the sign-in page.
 *
 * The widget runs on the check page's own origin (see `lib/botCheck`), never
 * on the app's, and posts each token here. This component only frames it,
 * listens for its messages, and says what is wrong when no token comes:
 * blocked by an ad blocker or network filter, failed, unsupported, timed out.
 * There is no way past it: without a token Supabase refuses the link anyway.
 */

import { useEffect, useRef, useState } from "react";

import {
  checkMessage,
  problemOf,
  problemText,
  RESET_MESSAGE,
  type CheckProblem,
} from "../lib/botCheck";

/** The frame's sandbox: see where it is set. */
export const FRAME_SANDBOX = "allow-scripts allow-same-origin allow-popups";

/** How long the check page has to say it loaded before it counts as blocked. */
export const READY_TIMEOUT_MS = 15_000;

interface BotCheckProps {
  /** The check page's origin (`botCheckSetting`). */
  origin: string;
  /** A token for the next link, or `null` when the last one is used up or gone. */
  onToken: (token: string | null) => void;
  /** Bump after each use of a token: the page drops it and fetches a new one. */
  resetCount: number;
}

export function BotCheck({ origin, onToken, resetCount }: BotCheckProps) {
  const frame = useRef<HTMLIFrameElement>(null);
  /** Bumped by Try again: a new key loads the frame afresh. */
  const [load, setLoad] = useState(0);
  const [problem, setProblem] = useState<CheckProblem | null>(null);
  const [passed, setPassed] = useState(false);
  const [ready, setReady] = useState(false);
  const report = useRef(onToken);
  report.current = onToken;

  useEffect(() => {
    function listen(event: MessageEvent) {
      const message = checkMessage(
        event,
        origin,
        frame.current?.contentWindow ?? null,
      );
      if (!message) return;
      if (message.type === "ready") {
        setReady(true);
        return;
      }
      if (message.type === "token") {
        setProblem(null);
        setPassed(true);
        report.current(message.token);
        return;
      }
      setPassed(false);
      report.current(null);
      setProblem(problemOf(message));
    }
    window.addEventListener("message", listen);
    return () => window.removeEventListener("message", listen);
  }, [origin]);

  useEffect(() => {
    if (ready) return;
    const timer = window.setTimeout(
      () => setProblem((p) => p ?? "blocked"),
      READY_TIMEOUT_MS,
    );
    return () => window.clearTimeout(timer);
  }, [ready, load]);

  useEffect(() => {
    if (resetCount === 0) return;
    setPassed(false);
    report.current(null);
    frame.current?.contentWindow?.postMessage(RESET_MESSAGE, origin);
  }, [resetCount, origin]);

  function tryAgain() {
    setProblem(null);
    setPassed(false);
    setReady(false);
    report.current(null);
    setLoad((n) => n + 1);
  }

  return (
    <div className="flex flex-col gap-2" data-testid="bot-check">
      <iframe
        key={load}
        ref={frame}
        src={`${origin}/`}
        title="Bot check by Cloudflare"
        // Scripts and its own origin (the check origin, never the app's) so
        // Turnstile runs; popups for its Privacy and Terms links. No
        // top-navigation and no forms: the frame cannot move this tab.
        sandbox={FRAME_SANDBOX}
        width={300}
        height={65}
        className="border-0"
      />
      <p role="status" className="sr-only">
        {passed ? "Bot check passed." : ""}
      </p>
      {problem && (
        <div role="alert" className="flex flex-col gap-2 text-sm">
          <p>{problemText(problem)}</p>
          <button
            type="button"
            onClick={tryAgain}
            className="self-start rounded border border-[var(--border-strong)] px-3 py-1"
          >
            Try again
          </button>
        </div>
      )}
    </div>
  );
}
