// The wasm module: the markup rules both frontends share, running in the
// browser (docs/web-port.md §3). `npm run wasm` builds it from
// crates/web-logic; the desktop and the server use the same Rust through
// their own links to those crates.

import init, { rich_text_html, version } from "./wasm/draftmux_web_logic";
import type { InitInput } from "./wasm/draftmux_web_logic";

let started: Promise<string> | null = null;

/** Loads the module once, answering with the version of the logic it holds.
 *  `built` is where to find it; the page leaves it out, so the module loads
 *  from beside its own URL, and a test hands over the bytes it read. */
export function loadLogic(built?: InitInput): Promise<string> {
  started ??= init(built === undefined ? undefined : { module_or_path: built }).then(version);
  return started;
}

/** The Rich text copy flavor's HTML, rendered by the same Rust the desktop's
 *  Copy uses. A2.4 grows this into the preview and the copy flavors. */
export function richHtml(markdown: string): string {
  return rich_text_html(markdown);
}
