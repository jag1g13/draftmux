import { describe, expect, it } from "vitest";

import { DraftSocket, MAX_BACKOFF_MS, PING_EVERY_MS } from "./client";
import type { ClientMessage, ServerMessage } from "./proto";

/** The socket the client is handed, recording what it was asked to send. */
class FakeSocket {
  sent: string[] = [];
  closed = false;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;

  send(data: string): void {
    this.sent.push(data);
  }

  close(): void {
    this.closed = true;
  }

  open(): void {
    this.onopen?.();
  }

  receive(message: unknown): void {
    this.onmessage?.({ data: JSON.stringify(message) });
  }

  drop(): void {
    this.onclose?.();
  }

  types(): string[] {
    return this.sent.map((raw) => (JSON.parse(raw) as ClientMessage).type);
  }
}

/** Timers the test fires by hand, so nothing waits for the clock. */
class FakeClock {
  private intervals = new Map<number, () => void>();
  private timeouts = new Map<number, () => void>();
  private next = 1;
  interval = 0;
  /** What each `after` was scheduled with, in order. */
  waits: number[] = [];

  every(intervals: number, run: () => void): () => void {
    this.interval = intervals;
    const id = this.next++;
    this.intervals.set(id, run);
    return () => this.intervals.delete(id);
  }

  after(milliseconds: number, run: () => void): () => void {
    const id = this.next++;
    this.waits.push(milliseconds);
    this.timeouts.set(id, run);
    return () => this.timeouts.delete(id);
  }

  tickIntervals(): void {
    for (const run of this.intervals.values()) run();
  }

  runTimeouts(): void {
    for (const [id, run] of this.timeouts) {
      this.timeouts.delete(id);
      run();
    }
  }

  get scheduled(): number {
    return this.timeouts.size;
  }

  get ticking(): number {
    return this.intervals.size;
  }
}

function harness(token = "aabb") {
  const sockets: FakeSocket[] = [];
  const clock = new FakeClock();
  const messages: ServerMessage[] = [];
  const statuses: string[] = [];
  const socket = new DraftSocket(
    {
      open: () => {
        const fresh = new FakeSocket();
        sockets.push(fresh);
        return fresh;
      },
      every: (milliseconds, run) => clock.every(milliseconds, run),
      after: (milliseconds, run) => clock.after(milliseconds, run),
    },
    token,
  );
  socket.onServerMessage((message) => messages.push(message));
  socket.onStatusChange((status) => statuses.push(status));
  return { socket, sockets, clock, messages, statuses, latest: () => sockets.at(-1) };
}

describe("the session socket", () => {
  it("greets with the token before anything the page asked for", () => {
    const { socket, sockets, latest } = harness();
    socket.start();
    const first = sockets[0];
    if (!first) throw new Error("no socket was opened");

    // A page knows which draft it wants before the connection is up.
    socket.send({ type: "subscribe", draftId: "abc" });
    expect(first.sent).toEqual([]);

    first.open();
    const last = latest();
    if (!last) throw new Error("no socket was opened");
    expect(last.types()).toEqual(["hello", "subscribe"]);
    expect(JSON.parse(last.sent[0] ?? "").token).toBe("aabb");
    expect(JSON.parse(last.sent[1] ?? "").draftId).toBe("abc");
  });

  it("keeps the connection alive with pings", () => {
    const { socket, clock, latest } = harness();
    socket.start();
    latest()?.open();
    expect(clock.ticking).toBe(1);
    expect(clock.interval).toBe(PING_EVERY_MS);

    clock.tickIntervals();
    expect(latest()?.types()).toEqual(["hello", "ping"]);
    expect(PING_EVERY_MS).toBe(20_000);
  });

  it("asks again after a drop, waiting longer each time", () => {
    const { socket, sockets, clock, statuses } = harness();
    socket.start();
    sockets[0]?.open();
    sockets[0]?.drop();

    expect(statuses).toEqual(["connecting", "open", "connecting"]);

    for (const _drop of [0, 1, 2, 3, 4, 5, 6]) {
      clock.runTimeouts();
      sockets.at(-1)?.drop();
    }
    // Each wait doubles ...
    expect(clock.waits.slice(0, 4)).toEqual([250, 500, 1000, 2000]);
    // ... up to the cap, so a server that is gone isn't hammered.
    expect(Math.max(...clock.waits)).toBe(MAX_BACKOFF_MS);
  });

  it("keeps what the page asked for across a drop", () => {
    const { socket, sockets, clock, latest } = harness();
    socket.start();
    socket.send({ type: "subscribe", draftId: "abc" });
    sockets[0]?.open();
    expect(sockets[0]?.types()).toEqual(["hello", "subscribe"]);

    sockets[0]?.drop();
    // The page re-asks while the connection is still coming back.
    socket.send({ type: "subscribe", draftId: "abc" });
    clock.runTimeouts();
    latest()?.open();
    expect(latest()?.types()).toEqual(["hello", "subscribe"]);
  });

  it("hands over only messages it knows", () => {
    const { socket, latest, messages } = harness();
    socket.start();
    latest()?.open();

    latest()?.receive({ type: "welcome", now: "2026-12-01T10:00:00Z", version: "0.8.0" });
    latest()?.receive({ type: "not-a-message" });
    latest()?.receive("nonsense");
    latest()?.receive("[1,2,3]");
    latest()?.receive({ noType: true });

    expect(messages.map((message) => message.type)).toEqual(["welcome"]);
  });

  it("stays down when the page is leaving", () => {
    const { socket, clock, statuses, latest } = harness();
    socket.start();
    latest()?.open();
    socket.stop();

    expect(statuses.at(-1)).toBe("closed");
    expect(latest()?.closed).toBe(true);
    clock.runTimeouts();
    expect(clock.scheduled).toBe(0);
  });
});
