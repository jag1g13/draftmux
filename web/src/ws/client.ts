// The browser's side of the draft session protocol: one WebSocket per tab.
//
// The token comes from the URL fragment and travels in the first frame, because
// a browser cannot set an Authorization header on a WebSocket. Everything else
// the page does is a `ClientMessage`; anything the server says is a
// `ServerMessage`. A dropped connection comes back on its own and the page
// resubscribes, which is what makes a server restart survivable.

import type { ClientMessage, ServerMessage } from "./proto";
import { parseServerMessage } from "./proto";

/** How often the client asks whether the connection is still alive. */
export const PING_EVERY_MS = 20_000;
/** The longest the client waits before trying again after a drop. */
export const MAX_BACKOFF_MS = 5_000;

/** The part of `WebSocket` the client uses, so a test can hand it a fake. */
export interface Socket {
  send(data: string): void;
  close(): void;
  onopen: (() => void) | null;
  onmessage: ((event: { data: string }) => void) | null;
  onclose: (() => void) | null;
}

export type Status = "connecting" | "open" | "closed";

export interface Hooks {
  /** Opens a socket to the server. Called again on every retry. */
  open: () => Socket;
  /** Schedules a keepalive ping; a test hands in fake timers. */
  every: (milliseconds: number, run: () => void) => () => void;
  /** Schedules one retry after a drop. */
  after: (milliseconds: number, run: () => void) => () => void;
}

export class DraftSocket {
  private socket: Socket | undefined;
  /** Whether the socket is open enough to write to. */
  private ready = false;
  private queue: ClientMessage[] = [];
  private attempts = 0;
  private stopped = false;
  private stopTimers: (() => void)[] = [];

  private readonly statusListeners = new Set<(status: Status) => void>();
  private readonly messageListeners = new Set<(message: ServerMessage) => void>();

  constructor(private readonly hooks: Hooks, private readonly token: string) {}

  /** Tells `listener` every time the connection changes. Stops on unmount. */
  onStatusChange(listener: (status: Status) => void): () => void {
    this.statusListeners.add(listener);
    return () => this.statusListeners.delete(listener);
  }

  /** Tells `listener` every message the server sent, after parsing. */
  onServerMessage(listener: (message: ServerMessage) => void): () => void {
    this.messageListeners.add(listener);
    return () => this.messageListeners.delete(listener);
  }

  /** Connects and keeps the connection up until [`stop`][DraftSocket.stop]. */
  start(): void {
    this.stopped = false;
    this.report("connecting");
    const socket = this.hooks.open();
    this.socket = socket;
    socket.onopen = () => this.onOpen();
    socket.onmessage = (event) => this.onMessage(event.data);
    socket.onclose = () => this.onClose();
  }

  stop(): void {
    this.stopped = true;
    for (const cancel of this.stopTimers) cancel();
    this.stopTimers = [];
    this.socket?.close();
    this.socket = undefined;
    this.ready = false;
    this.report("closed");
  }

  /** Sends one message, or queues it until the connection is up again. */
  send(message: ClientMessage): void {
    const socket = this.socket;
    if (!this.ready || socket === undefined) {
      this.queue.push(message);
      return;
    }
    socket.send(JSON.stringify(message));
  }

  private report(status: Status): void {
    for (const listener of this.statusListeners) listener(status);
  }

  private onOpen(): void {
    this.ready = true;
    this.attempts = 0;
    this.report("open");
    this.send({ type: "hello", token: this.token });
    this.stopTimers.push(
      this.hooks.every(PING_EVERY_MS, () => this.send({ type: "ping" })),
    );
    const queued = this.queue;
    this.queue = [];
    for (const message of queued) this.send(message);
  }

  private onMessage(raw: string): void {
    const message = parseServerMessage(raw);
    if (message !== undefined) {
      for (const listener of this.messageListeners) listener(message);
    }
  }

  private onClose(): void {
    for (const cancel of this.stopTimers) cancel();
    this.stopTimers = [];
    this.socket = undefined;
    this.ready = false;
    if (this.stopped) return;
    this.report("connecting");
    // Doubling the wait per failure, capped, so a server that is starting
    // comes back quickly and one that is gone isn't hammered.
    const wait = Math.min(MAX_BACKOFF_MS, 250 * 2 ** this.attempts);
    this.attempts += 1;
    this.stopTimers.push(this.hooks.after(wait, () => this.start()));
  }
}

/** The socket over the page's own origin, on the same port as the assets. */
export function browserSocket(): () => Socket {
  return () => {
    const scheme = window.location.protocol === "https:" ? "wss" : "ws";
    return new WebSocket(`${scheme}://${window.location.host}/ws`) as unknown as Socket;
  };
}
