// The wire protocol, as TypeScript.
//
// Until A1.1 generates this from the server's `proto.rs` with ts-rs, it is
// written by hand and kept equal to §5 of docs/web-port.md. Payloads map 1:1 to
// the Rust types they mirror, in the serde default of externally tagged enums:
// `{"Effect": …}`, `{"type": "loadText", …}`-style tags become the `type` field
// here so a switch stays readable.

/** What a draft's editor holds, and everything the session guards it with. */
export interface Session {
  draftId: string;
  epoch: number;
  revision: number;
  running: boolean;
  meta: Meta;
}

/** A draft's `meta.json`, as far as the browser needs it. */
export interface Meta {
  id: string;
  title: string;
  target: Target;
  cwd: string;
  backend: string;
  firstDraftPending: boolean;
  updatedAt: string;
}

/** Where the draft is going, which decides how it previews and copies. */
export type Target = "github" | "githubFile" | "slack" | "rich" | "plain";

/** One sidebar row, active or archived. */
export interface DraftRow {
  id: string;
  title: string;
  updatedAt: string;
  running: boolean;
  reviewUnreviewed: number;
}

/** What the session tells the frontend to do, one at a time. */
export type Effect =
  | { type: "loadText"; epoch: number; text: string }
  | { type: "replaceText"; epoch: number; text: string }
  | { type: "replaceRange"; epoch: number; revision: number; range: Range; text: string }
  | { type: "replaceAll"; epoch: number; revision: number; text: string }
  | { type: "askOutsideEdit"; question: OutsideEditQuestion }
  | { type: "prompt"; text: string; saved: { ok: string } | { err: string } }
  | { type: "offer"; text: string };

/** A byte range in the draft's text. */
export type Range = [start: number, end: number];

/** The question of which version to keep after a write from outside. */
export interface OutsideEditQuestion {
  id: string;
  epoch: number;
  disk: string;
}

export type OutsideEditChoice = "useNew" | "keepMine" | "dismissed";

/** A line of the chat, as the server's transcript reducer folds it. */
export interface TranscriptItem {
  kind: "user" | "assistant" | "tool" | "failure" | "notice" | "summary";
  text?: string;
  tool?: ToolRow;
  error?: string;
  retry?: { type: "prompt"; text: string } | { type: "history" };
}

export interface ToolRow {
  id: string;
  name: string;
  detail?: string;
  status: "running" | "done" | "stopped";
  output?: string;
  patch?: string;
  isError?: boolean;
}

/** A selection action's request, and what it produced. */
export interface SelectionStart {
  id: string;
  action: string;
  range: Range;
  text: string;
}

/** Client to server. One WebSocket per tab. */
export type ClientMessage =
  | { type: "hello"; token: string }
  | { type: "subscribe"; draftId: string }
  | { type: "unsubscribe" }
  | { type: "edited"; sinceRevision: number; text: string }
  | { type: "answer"; question: string; choice: OutsideEditChoice }
  | { type: "send"; text: string; quotes: string[] }
  | { type: "stop" }
  | { type: "compact" }
  | { type: "selectionStart"; request: SelectionStart }
  | { type: "selectionCancel"; id: string }
  | { type: "selectionWarm"; draftId: string }
  | { type: "option"; id: string; range: Range; text: string }
  | { type: "ghost"; continuation: boolean }
  | { type: "review"; op: "keep" | "finish" | "revert" | "restoreBefore" }
  | { type: "toggleTask"; path: number[] }
  | { type: "settings"; op: { get: true } | { save: unknown } }
  | { type: "ping" };

/** Server to client. Times are the server's; the client renders from `now`. */
export type ServerMessage =
  | { type: "welcome"; now: string; version: string }
  | { type: "session"; session: Session }
  | { type: "effect"; effect: Effect }
  | { type: "drafts"; rows: DraftRow[]; archived: DraftRow[]; now: string }
  | { type: "transcript"; items?: TranscriptItem[]; records?: unknown }
  | { type: "selection"; event: SelectionEvent }
  | { type: "ghost"; event: { text: string } | { options: string[] } | { failed: string } }
  | { type: "review"; hunks: unknown[]; decorations: unknown[]; positions: unknown[] }
  | { type: "models"; list: Model[]; current?: string; thinking?: string }
  | { type: "toast"; message: string }
  | { type: "error"; message: string }
  | { type: "pong" };

export type SelectionEvent =
  | { type: "started"; id: string }
  | { type: "preview"; id: string; text: string }
  | { type: "option"; id: string; index: number; text: string }
  | { type: "done"; id: string }
  | { type: "failed"; id: string; message: string }
  | { type: "parked"; count: number };

export interface Model {
  provider: string;
  id: string;
}

/** Parses one frame, refusing anything that isn't a message of a known type. */
export function parseServerMessage(raw: string): ServerMessage | undefined {
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null) return undefined;
  const type = (value as { type?: unknown }).type;
  if (typeof type !== "string") return undefined;
  const known = [
    "welcome",
    "session",
    "effect",
    "drafts",
    "transcript",
    "selection",
    "ghost",
    "review",
    "models",
    "toast",
    "error",
    "pong",
  ];
  return known.includes(type) ? (value as ServerMessage) : undefined;
}

/** The URL fragment the page is opened with holds the token. */
export function tokenFromFragment(fragment: string): string {
  return fragment.replace(/^#/, "");
}
