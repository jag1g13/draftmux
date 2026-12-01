// The wire protocol, as the page sees it.
//
// The shapes come from the server: `crates/server/src/proto.rs` is the one
// place they are written down, and ts-rs generates these files into
// `web/src/proto/` from it (`cargo test -p draftmux-server proto` regenerates,
// and CI fails when the checked-in files are stale). What is hand-written here
// is only how the page uses them.

export type { AgentEvent } from "../proto/AgentEvent";
export type { AgentState } from "../proto/AgentState";
export type { ClientMessage } from "../proto/ClientMessage";
export type { DraftMeta } from "../proto/DraftMeta";
export type { DraftRow } from "../proto/DraftRow";
export type { Effect } from "../proto/Effect";
export type { GhostEvent } from "../proto/GhostEvent";
export type { SelectionEvent } from "../proto/SelectionEvent";
import type { ServerMessage } from "../proto/ServerMessage";
export type { ServerMessage };
export type { Session } from "../proto/Session";
export type { TranscriptItem } from "../proto/TranscriptItem";

/**
 * Every message the server sends, which doubles as the check on what arrives:
 * a message of a type this doesn't name is dropped rather than trusted.
 * Adding a message to `proto.rs` makes this object fail to typecheck until the
 * page knows about it.
 */
const SERVER_KINDS: Record<ServerMessage["type"], true> = {
  welcome: true,
  session: true,
  effect: true,
  drafts: true,
  transcript: true,
  agent: true,
  selection: true,
  ghost: true,
  models: true,
  toast: true,
  error: true,
  pong: true,
};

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
  return typeof type === "string" && type in SERVER_KINDS
    ? (value as ServerMessage)
    : undefined;
}

/** The URL fragment the page is opened with holds the token. */
export function tokenFromFragment(fragment: string): string {
  return fragment.replace(/^#/, "");
}
