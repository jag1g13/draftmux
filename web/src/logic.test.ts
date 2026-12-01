// @vitest-environment node
// The wasm module, loaded and called the way the page loads and calls it.
// `npm run wasm` builds it from crates/web-logic.

import { readFileSync } from "node:fs";

import { expect, test } from "vitest";

import { loadLogic, richHtml } from "./logic";

/** The built module, read from disk the way the browser fetches it. */
function built(): Uint8Array {
  const file = new URL("./wasm/draftmux_web_logic_bg.wasm", import.meta.url);
  return new Uint8Array(readFileSync(file));
}

test("the page can show which build of the logic it runs", async () => {
  expect(await loadLogic(built())).toMatch(/^\d+\.\d+\.\d+$/);
});

test("the browser gets the desktop's markup rules", async () => {
  await loadLogic(built());
  const html = richHtml("# Short\n\nAsk *pi*.\n");
  expect(html).toContain(">Short<");
  expect(html).toContain("<i>pi</i>");
});
