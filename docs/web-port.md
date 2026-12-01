# Draftmux Web Port — Development Spec & Tasks

Status: planning complete, implementation starting. This is the master
document for porting Draftmux to a web UI that runs in a container next to
the user's coding agent, while keeping the gpui desktop app alive in
parallel. All work lands as small, upstreamable pull requests on the fork
first; upstreaming is proposed once the work is done.

Ground rules that apply to every task in this document:

- The desktop app keeps working at all times. Anything both frontends need
  lives in a gpui-free crate; the gpui app is only touched at extraction
  seams.
- The server never depends on `crates/draftmux` (it pulls in gpui). Every
  piece of logic it needs is extracted first.
- Agent process launch arguments move behind the server **byte-identical**
  (`LaunchSpec` args, `PI_CACHE_RETENTION=long`, session-ID preservation,
  identical prompt prefix). This preserves the prompt-cache economy
  (`crates/draftmux/src/selection/cache_tests.rs` asserts ≥80 % cached
  input; re-run those checks whenever the agent-start path changes).
- Follow `AGENTS.md` validation rules locally (scoped `cargo test -j 2 -p
  <crate> --target`, no workspace-wide runs); full matrix runs stay in CI.

## 1. Goals and non-goals

Goals:

1. A web UI, feature-equivalent to the desktop app, served by a headless
   Rust server that reuses the existing logic crates.
2. Runs in a container next to the coding agent (pi / Claude Code at first,
   OpenCode and Hermes later). The host only needs a browser; agent
   credentials, profiles, session files and prompt caches stay inside the
   container.
3. The `draftmux` CLI contract (`open`, `show`, `save`, `list`, `restore`,
   `skill`) keeps working unchanged from the agent's point of view, inside
   the container served by the server binary (and on the desktop as today).
4. Everything structured as an upstreamable, additive PR series.

Non-goals (v1):

- Multi-user hosted service (per-user credentials, remote workspaces,
  sandboxing, database backend). The protocol is designed so this stays
  possible later, but nothing in it blocks v1.
- Replacing or degrading the desktop app.
- Native OpenCode/Hermes backends before the pi-based web port is done
  (Workstream B comes after Workstream A).

## 2. Current architecture in one page

What a web port reuses as-is (all gpui-free today):

| Crate | Role |
|---|---|
| `core` | `Session` state machine: request → `Outcome { effects, deadline }`, `Epoch`/`revision` staleness guards (`src/session.rs:30`); drafts list (`drafts.rs`), review/diff/decorations, history |
| `agent` | backend-neutral `Agent` trait + streaming `Event` enum + `Transcript` reducer (`src/lib.rs:27`, `transcript.rs:250`), quotes |
| `pi-rpc` | drives `pi --mode rpc` (stdio JSONRPC, own threads, no tokio) |
| `claude-rpc` | drives Claude Code `stream-json`, `DraftSession` adopt/resume, `DraftPolicy`, `Oneshot` selection calls |
| `markup` | pure-Rust target parsers → neutral `Document` AST + source maps + token highlighting + HTML/RTF serializers; wasm-compatible |
| `storage` | drafts on disk: `<data>/drafts/<id>/{draft.md,meta.json,meta.lock,session/,history.json}`, atomic writes, flock |
| `settings`, `pi-profiles`, `claude-convert`, `process` | settings cascade; profile/model discovery; Claude→pi conversion; process-group kill |

What the port rewrites as web frontend (~20k lines of gpui code in
`crates/draftmux` + `crates/editor`): `chrome.rs` (window shell),
`chat.rs`, `selection_popover.rs`, `markup_view.rs`,
`settings_window.rs`, the custom editor element + `inline_text.rs` (a
re-implementation of browser inline layout the browser gives us for
free), native popups/menus/clipboard flavors.

Key seams that make this mechanical rather than exploratory:

- `draftmux_core::Session` returns `Effect`s the desktop applies in
  `Chrome::apply` (`crates/draftmux/src/chrome.rs:1564-1630`) — the server
  applies the same effects as protocol messages instead.
- The chat column is a transcription layer over `Arc<dyn Agent>` +
  `agent::Transcript` (`chat.rs:532-625, 932-975`) — the server ports only
  the glue.
- Selection calls are already a pure engine
  (`crates/draftmux/src/selection.rs:365`, `selection/stream.rs`), driven
  by the popover through callbacks.

Hardcoded references above were verified during planning; re-check line
numbers when implementing.

## 3. Target architecture

```
Container
├─ draftmux-server (crates/server — axum + tokio, no gpui)
│    ├─ static web assets (web/dist) at /
│    ├─ HTTP: /api/* (REST), /api/ipc (CLI), /healthz
│    ├─ WebSocket: /ws (draft session protocol, see §5)
│    ├─ drafts Store on $DRAFTMUX_DATA_DIR (same layout as desktop)
│    ├─ SessionActor per open draft (owns core::Session)
│    ├─ AgentActor per draft (Arc<dyn Agent>, agent::Transcript folding)
│    ├─ selection engine (crates/selection), warm prestart
│    ├─ file watch (1 s poll) + autosave deadlines + outside-edit questions
│    └─ server-mode CLI subcommands: open/show/save/list/restore/skill/skill-install
├─ pi binary, claude binary, credentials, ~/.pi*, ~/.claude
└─ coding agent runs here (skill hands off via server-mode CLI)

Browser (host → http://host:PORT)
├─ web/ — Vite + React + TypeScript (strict) + CodeMirror 6
├─ crates/web-logic — Rust → wasm32, wasm-bindgen surface over `markup`
│    + ported pure helpers (app-level source map, unchanged-range guard, find scan)
└─ styles from website/demo CSS as visual reference; design tokens from theme.rs palette
```

Decisions:

- **Frontend**: TypeScript + React + CodeMirror 6 (confirmed with product
  owner). State: a small `zustand` store per draft over one WS connection;
  all shared logic in Rust/wasm or in the server.
- **Server**: axum + tokio in a new crate; the existing RPC crates'
  futures are executor-agnostic single-threaded-thread + channel designs
  and are driven from tokio tasks unchanged. The `core` state machine is
  synchronous and runs on a dedicated actor thread (see §6).
- **Deployment**: `Dockerfile` + `compose.example.yaml`; server binds
  `127.0.0.1:7433` by default (`--bind 0.0.0.0:7433` in the container,
  `DRAFTMUX_PORT`/`DRAFTMUX_BIND` overrides). Auth per §7.
- **Server is Linux-only** in practice (container target); the browser is
  the cross-platform UI. The desktop keeps covering macOS/Windows.
- **Draft write detection**: unchanged — the pi extension's
  `tool_call` guard (`pi-extension/draftmux.ts:193`), Claude's
  `DraftPolicy` hook; `Event::ToolFinished{draft_write}` triggers a
  re-read of `draft.md` on the server side.

## 4. Workstream E — shared-code extractions (enables everything)

Zero behavior change: move code + its tests, update imports in the
desktop, keep CI green. One PR per extraction. These are the PRs that make
the rest upstreamable: the server and the desktop compile against the same
crates instead of sharing by copying.

- **E1 — `crates/selection`** (new crate): move
  `crates/draftmux/src/selection.rs` + `selection/stream.rs` +
  `selection/cache_tests.rs` (they are gpui-free; the desktop's
  `selection_popover.rs` keeps working via the new crate path).
- **E2 — `crates/handoff`** (new crate): move the gpui-free handoff and
  draft-creation logic out of `crates/draftmux`: `source.rs` (session-file
  detection), the create/fork/snapshot/convert core of `open.rs` (not its
  stdin/exit-code shell), `edit.rs`'s `Env`/`session_settings`/
  `empty_session`, `sample.rs`, `blank.rs`, `resources.rs` (pi-extension
  locator, used by both server and desktop binaries),
  `skill.rs` install logic + `skill.md` resolution
  (`include_str!` from the shared source file, both binaries embed the
  same text), plus `show.rs`/`save.rs`/`list.rs`/`restore.rs` bodies as
  library functions (the CLIs keep their argument parsing), and the
  `pi_agent`/`claude_agent` constructor glue from `chat.rs`
  (`chat.rs:2712/2787`) so both binaries build agents the same way.
- **E3 — additions to `crates/core`**: move
  `chrome/preview_work.rs` (single-flight preview work + `unchanged_range`),
  the app-level diff source map `draftmux/src/source_map.rs`,
  and the pure find-scan half of `chrome/find.rs` (paragraph
  registration + matching).
- **E4 — additions to `crates/agent`**: move `edit_changes.rs`
  (word-hunks of agent patches, used by chat rows on both frontends).
- **E5 — `shell-env` de-coupling**: make the crate's gpui dependency an
  optional `gpui` feature (desktop enables it; server uses
  `ShellEnv::capture()` directly, or process env in container mode).
- **E6 — serde-ready core types** (no wire types in `core`): add serde
  derives only where trivially derivable; the server crate defines its
  wire DTOs mirroring `Effect`, `Question`/`Choice`, `agent::Event`,
  `Transcript::Item`, `History/Message/ToolCall`, `Meta`, review types —
  one `proto.rs` module as the single source of truth, plus generated TS
  types (ts-rs) exported into `web/src/proto/`.

## 5. Wire protocol (draft, finalized in A0/A1)

One WebSocket per client at `/ws`, JSON envelopes tagged by `type`;
payloads map 1:1 to existing types. REST under `/api` for simple CRUD.
Auth per §7. Exact JSON shapes are pinned by tests in
`crates/server/tests/protocol.rs` (fake-agent driven) and the generated TS
types are the contract for `web/`.

Client → server (WS):

| Message | Maps to |
|---|---|
| `hello { token }` | auth (also supported via HTTP header) |
| `subscribe { draftId }` / `unsubscribe` | focus/deselect (core `select`/`deselect`) |
| `edited { sinceRevision, text }` | core `edited` (autosave runs server-side) |
| `answer { question, choice }` | core `answer` (outside-edit conflict) |
| `send { text, quotes }` | chat prompt with selection quotes |
| `stop { }` / `compact { }` | agent abort/compact |
| `selectionStart { id, action, range, text }` | `crates/selection` request |
| `selectionCancel { id }` | cancel in-flight selection call |
| `selectionWarm { draftId }` | prestart warm fork |
| `option { … }` | core `option_applied` (tracks the edit in review) |
| `ghost { continuation }` | start/cancel sentence continuation |
| `review { op }` | core `keep` / `finish` / `revert` / `restore_before` |
| `toggleTask { path }` | preview checkbox click (source-map validated) |
| `settings { get / save }` | settings crate |
| `ping` | keepalive |

Server → client (WS):

| Message | Maps to |
|---|---|
| `session { meta, epoch, revision, running, frontendState }` | full state on subscribe |
| `effect { … }` | one `core::Effect` each: `loadText`, `replaceText`, `replaceRange`, `replaceAll`, `askOutsideEdit`, `prompt`, `offer` |
| `drafts { rows, archived }` | `Drafts` scan (focus/activation/archive moments) |
| `transcript { item deltas, compaction, contextTokens, retry, modelState, records }` | `agent::Transcript` + `agent::Event` folding |
| `selection { started, preview, option, done, failed, parked }` | engine callbacks |
| `ghost { text | options | failed }` | continuation stream |
| `review { hunks, decorations, positions }` | core diff/decorations state |
| `models { list, current, thinking }` | `Agent` model/thinking state |
| `toast` / `error { … }` | user-visible failures |
| `pong` | keepalive |

Clock/time: server stamps all times; client renders relative times from a
server-provided `now` on each message (avoids clock skew).

## 6. Server component design

- **SessionActor** (one per open draft, dedicated OS thread): owns
  `draftmux_core::Session`; receives a mailbox of protocol messages;
  every core method call returns an `Outcome` whose `Effect`s are
  serialized to subscribers in order; `Outcome.deadline` parks the thread
  until the autosave wake (interruptible by new mail — mirrors the
  desktop's armed timer). The 1 s outside-edit poll `check_outside`
  runs on the same thread. Only this thread touches the `Session`.
- **AgentActor** (tokio task per draft): the transcription of
  `chat.rs:532-625` + `932-975`: build `PiAgent`/`ClaudeAgent` via the
  `pi_agent`/`claude_agent` constructor logic (moved with E2/E5), call
  `focus/blur`, forward `Event` streams into `agent::Transcript::apply`,
  forward item deltas + records to subscribers, and route
  `ToolFinished{draft_write:true}` to the SessionActor as a
  `session.agent_wrote` message (which re-reads `draft.md`).
- **Selection engine**: `crates/selection` used verbatim from a blocking
  task pool; requests are tagged with an id; the `Warm` prestart lifecycle
  keeps its cache-fingerprint key untouched.
- **Drafts listing**: rescan on subscribe-focus, archive/unarchive,
  `show`/`save` from the CLI, and a 5 s rescan timer to reflect
  app/CLI activity.
- **Server-mode CLI**: `draftmux-server open …` etc. reuse the
  functions moved in E2; `open` ends with an HTTP IPC focus to the
  running server instead of the desktop's UDS (`POST /api/ipc` with the
  existing `Request` JSON from `ipc.rs:52`). When both desktop and server
  run, the CLI messages whichever frontends answer (UDS first, then
  HTTP).
- **Static assets**: `web/dist` embedded via `include_dir` at release
  builds (single-binary container image), served with immutable
  cache headers on hashed assets.

## 7. Auth and exposure

- On first start the server generates a random 32-byte token, writes
  `server.json` into the data dir: `{ port, token, pid, startedAt }`
  (0600). It prints a ready-to-open URL with the token in the **fragment**
  (`http://host:7433/#<token>`); the page stores it and sends it as an
  `Authorization: Bearer` header thereafter (fragment → never in server
  logs or referrers).
- The server-mode CLI reads `server.json` for its own IPC calls.
- WS upgrade requires: valid token, and `Origin` matching the configured
  bind (deny unknown origins when bound to 0.0.0.0; document reverse-proxy
  TLS in the container guide).
- No cross-origin cookies, no CSRF surface beyond the token itself.

## 8. Web frontend design notes

- **Editor adapter**: CodeMirror 6 wrapped as `EditorApi`, implementing
  the desktop editor's public contract
  (`crates/editor/src/editor.rs:441-930`) slice by slice: text edits →
  debounced `edited` with local revision; undo grouping tuned to match
  `Buffer`'s `EditKind` coalescing (its tests at `crates/editor/src/buffer.rs`
  are the spec, 38 % of that file); tracked passages as decorations with
  `TrackedId` semantics; flash/marked/found decorations later.
- **Ghost text**: CM6 decoration layer; Tab accepts all, Alt+Right accepts
  a word (mirrors editor ghost behavior).
- **Preview**: wasm `markup` parse per target; React renderer over the
  `Document` AST; `Token` classes → CSS variables (hexes from
  `markup_view.rs:349-371`); Slack `posted` transformations render as
  footnotes exactly as the desktop does; task clicks validated by the
  ported `unchanged_range` before sending `toggleTask`.
- **Selection mirroring**: DOM selection in the preview ↔ document node
  paths ↔ wasm source maps ↔ CM ranges, using the ported app-level
  diff source map. Keeping this in tested Rust (wasm) is deliberate.
- **Copy**: `text/plain` + `text/html` via the wasm HTML serializers
  (`rich_text::html` for Rich target, `rich::html` for Slack). Known
  degradation: browsers cannot write Chromium's custom `slack/texty`
  pickle format, so Slack mentions paste as HTML — accepted, documented.
- **Multi-tab**: all subscribers receive broadcast effects; edits carry
  `sinceRevision`, stale bases are rejected with a resync (epoch/revision
  guards in core already provide the semantics). v1 policy: one tab
  actively edits a draft at a time is the supported mode.
- **Coexistence with desktop**: both may run against the same drafts dir
  (storage handles multi-process: flock, atomic writes). Outside-edit
  detection reconciles cross-frontend edits at 1 s granularity. Supported
  mode remains: one frontend actively edits a given draft at a time.

## 9. Tasks

Effort: S ≤ 2 days, M ≤ 1 week, L > 1 week. Sequential within a phase
unless noted. Each task ends with its `Done when` acceptance criteria; a
task is not done until its scoped tests and lint pass locally and CI is
green on the fork.

### Phase 0 — setup and scaffolding

- [ ] **A0.1** Repo hygiene: `upstream` remote ✓, `.gitignore` entries for
  `web/node_modules`, `web/dist`, `target/wasm*`; install the quality
  tools and hooks (`cargo install just git-format-staged`, then
  `just install-hooks`) — `just` is **not** on PATH on the current dev
  machine yet, so run this before the first commit.
- [ ] **A0.2** `crates/server` skeleton: axum + tokio, `/healthz`, static
  file serving, `--bind`, token generation + `server.json`, structured
  logging. Done when: `cargo test -j 2 -p draftmux-server` covers token
  + auth middleware with a request without/with token.
- [ ] **A0.3** `crates/web-logic` skeleton: wasm-bindgen surface with one
  smoke function, `wasm-pack` wired, `web/` Vite scaffold loads it.
  Done when: `cargo check -p draftmux-web-logic --target wasm32-unknown-unknown`
  and `npm run build` both pass.
- [ ] **A0.4** `web/` scaffold: Vite + React + TS strict + Vitest + CM6
  stub + WS client with typed envelope (hand-written until ts-rs lands in
  E6). Done when: `npm test` (Vitest smoke) and `npm run build` pass.
- [ ] **A0.5** CI: fork-friendly jobs — server clippy/test, wasm target
  check, `web` lint/build/test; the existing matrix keeps covering the
  desktop. Done when: all jobs green on a throwaway branch PR.
- [ ] **A0.6** `Dockerfile` + `compose.example.yaml` + docs notes (multi-
  stage: cargo build server + wasm + web dist; image carries pi/claude
  install *shims* documented, not baked). Done when: image builds and
  `/healthz` responds in the built container.

### Phase 1 — headless server (pi backend)

- [ ] **A1.1** E6 serde/DTO work: server `proto.rs` mirroring `Effect`,
  `agent::Event`, `Transcript::Item`, `History`, `Meta`, review types +
  ts-rs generation into `web/src/proto/`. Done when: round-trip tests
  (serde) pass and TS types compile.
- [ ] **A1.2** SessionActor + effect application (port of
  `Chrome::apply`), autosave deadline thread, outside-edit poll, WS
  subscribe/edited/answer flows. Done when: integration test with
  `fake-pi` drives open → first draft → streamed edit → autosave →
  `show` and the transcript of WS effects matches the desktop's
  behavior (golden test).
- [ ] **A1.3** AgentActor (port of chat glue): agent creation, focus,
  streaming into transcript items, records → `meta.json`, draft-write
  re-read. Done when: fake-pi e2e includes a crash + retry cycle.
- [ ] **A1.4** Drafts + handoff REST/WS: list/subscribe/archive/restore;
  server-mode CLI `open` (E2 functions) with `POST /api/ipc` focus.
  Done when: the fake-agent e2e runs headlessly end-to-end; real-pi
  cache checks pass (`cargo test -j 2 -p draftmux-server cache_ -- --ignored`)
  on an Anthropic and an OpenAI model.
- [ ] **A1.5** Selection endpoints: start/cancel/stream + warm prestart,
  reusing `crates/selection` unchanged. Done when: fake-pi selection
  test streams previews and options; warm-reuse fingerprint test passes.
- [ ] **A1.6** Settings endpoints + `apply_login`-style env: server
  process-env mode for `ShellEnv` (container), login-shell capture behind
  a flag. Done when: settings round-trip and resolution endpoints tested.

### Phase 2 — web shell: drafts, editor, preview

- [ ] **A2.1** Theme + layout tokens: CSS variables from `theme.rs`
  palette; sidebar/toolbar/split-pane shells; light/dark. Done when:
  visual check against `website/demo` screenshots in both themes.
- [ ] **A2.2** Drafts sidebar: rows, archive section, keyboard nav,
  relative times. Done when: works against test-fixture data dir over WS.
- [ ] **A2.3** Editor adapter core: CM6 + `EditorApi` (text, undo
  coalescing matching `Buffer` spec tests, debounced `edited`, revision
  handling, resync). Done when: Vitest tests for coalescing semantics and
  revert/replace-range application pass.
- [ ] **A2.4** wasm markup surface: parse/parse_mapped/highlight/format/
  toggle_task/frontmatter/posted/emoji via wasm-bindgen; browser fixture
  gallery page seeded from `crates/markup/tests/fixtures` (100+ files).
  Done when: gallery renders all fixtures in all targets, light/dark.
- [ ] **A2.5** Preview renderer: React `Document` renderer per target,
  slack footnotes, task toggle round-trip, flash-on-synchronous-edit.
- [ ] **A2.6** Selection mirroring: preview ⇄ editor ranges via wasm
  source maps; select-in-preview highlights editor and vice versa.
  Done when: mirroring tests over fixture fixtures (ported pure logic
  tests live in the wasm crate; DOM parts tested via Vitest).
- [ ] **A2.7** Copy flavors + autosave UX + save-error toasts.
  Done when: `text/html` paste into rich editors verified manually
  (GitHub + browser-compose), degradation documented.

### Phase 3 — chat and handoff

- [ ] **A3.1** Transcript UI: streaming items, tool rows with patch
  hunks (E4), retry/abort/compaction rows, context meter.
- [ ] **A3.2** Composer with quotes; send/stop/compact; first-draft
  pending → prompt → accept; `prompt`/`offer` effect handling.
- [ ] **A3.3** Draft-write reconciliation UX in web: effects land in CM,
  selection preservation on `replaceRange`, flash ranges, outside-edit
  dialog. Done when: fake-agent chat e2e in browser against server, and
  desktop/web A/B on the same draft looks right.
- [ ] **A3.4** Model picker + thinking level UI (model list endpoints
  from pi-rpc). Done when: switching models mid-session works vs fake
  and real pi (one `-- --ignored` run).

### Phase 4 — selection actions, ghost completion, review

- [ ] **A4.1** Selection popover web UI: actions list (custom actions
  from settings), running/preview stream, apply → `option_applied`,
  parked-request badges (max 4), comment mode with quote.
- [ ] **A4.2** Ghost completion: continuation inline ghost (Tab/Alt+Right
  accept), `ContinueOptions` at caret. Done when: fake-agent e2e drives
  both modes; cache fingerprint test still ≥80 %.
- [ ] **A4.3** Review mode: three columns, redline marks in preview
  (mapped parse), keep/revert/finish, origin tooltips, partner scroll
  sync. Done when: review parity checklist vs desktop passes.

### Phase 5 — settings, find, hardening

- [ ] **A5.1** Settings pages (general, agent directories, selection
  actions) + resolution previews; hot-reload via file watch.
- [ ] **A5.2** Find bar across editor + preview paragraphs (ported scan
  logic in wasm); help overlay + keyboard map.
- [ ] **A5.3** Multi-tab resync, reconnect/replay, keepalive.
- [ ] **A5.4** Container hardening: origin allowlist, security headers,
  healthcheck, image size (lazy-load the syntax grammar payload if
  needed), reverse-proxy TLS guide, `draftmux-server --print-url`.
  Done when: `docker compose up` + browser + real pi session produces a
  polished draft end-to-end (manual sign-off), and the release notes/
  website quickstart section exists on a branch.

### Workstream B — OpenCode and Hermes backends (after Phase 5)

- [ ] **B0.1** OpenCode spike (research distillation into
  `docs/backend-opencode.md`): HTTP API (`opencode serve`), session
  fork/prompt/abort events, permission rules for draft-only edit
  enforcement, skills install targets, provider config, cache behavior.
- [ ] **B0.2** Hermes spike (`docs/backend-hermes.md`): ingest
  `hermes-agent.nousresearch.com/docs/llms-full.txt` + repo; session
  storage format, headless control mode, approval hooks, skills.
- [ ] **B1.1** Schema generalization: `Meta.source.kind` +
  `storage::Backend` + settings `backend` enum + selection `Backend` +
  handoff skill install per agent's skills mechanism.
- [ ] **B2.1** `crates/opencode-rpc`: HTTP client backend implementing
  `Agent`; fake-opencode test double (small HTTP fake).
- [ ] **B2.2** OpenCode handoff path + selection one-shot parity +
  per-backend cache tests + server CLI parity. Done when: e2e with real
  OpenCode in container.
- [ ] **B3.1/B3.2** Same for `crates/hermes-rpc` after its spike.
- [ ] **B4.1** Desktop parity check: model picker, thinking levels, chat
  behavior for both new backends on the gpui frontend (should fall out
  of the trait, but verify).

## 10. Testing and validation policy

- Local (per AGENTS.md): scoped, `cargo test -j 2 -p <crate>` (+ `--target`
  where needed); `just shellcheck` + affected `scripts/test-*` for script
  changes; skip tests for trivial edits; real-pi smoke tests (`-- --ignored`)
  at most once per relevant change; prompt-cache checks
  (`cargo test -j 2 -p draftmux --bin draftmux cache_ -- --ignored`, now
  also `-p draftmux-server`) once whenever arguments, environment or
  session files of agent-start paths change, on both an Anthropic and an
  OpenAI model. Report what ran and what was deferred.
- Frontend: Vitest for adapters/renderers; a headless fixture gallery page
  doubles as the visual test surface; Playwright smoke only in CI later
  (A5.4).
- Protocol: the fake-agent golden test (A1.2) is the contract; any change
  to `proto.rs` must update TS types in the same PR (generation is
  checked by CI).
- CI (on the fork): existing macOS/Linux/Windows matrix keeps guarding the
  desktop; add server (linux), wasm target, and web (node) jobs. No
  secrets are required for any of them.

## 11. Git and PR workflow

- Remotes: `origin = git@github.com:jag1g13/draftmux.git` (your fork, ✓),
  `upstream = raine/draftmux` (✓). Fork `main` stays a fast-forward of
  `upstream/main`: `git fetch upstream && git push origin upstream/main:main`.
- Never commit to `main`. One branch per task ID (e.g. `A1.2-session-actor`),
  one PR into fork `main`, merged when CI + review pass. Keep PRs small:
  E-series extractions are pure moves; server/web PRs are additive.
- When all is done and you are satisfied: propose the slice series upstream
  (rebased or as one PR per milestone). History is kept upstream-ready:
  repo commit conventions (≤80-char subjects, pre-commit formatting),
  CHANGELOG entries per feature.
- Definition of Done for every PR: scoped tests pass locally, fork CI
  green, desktop behavior unchanged (gpui crate still compiles + its
  tests pass in CI), no secrets, CHANGELOG bullet, description states
  which task IDs it covers.

## 12. Risks and mitigations (carried forward)

| Risk | Mitigation |
|---|---|
| Editor fidelity gaps (IME, undo, multi-select) | CM6 adapter modeled on the Buffer tests as spec; desktop stays available for A/B during and after |
| Prompt-cache regression behind the server | byte-identical launch args rule (§3); cache harness runs on server paths from A1.4 onward |
| Dual-frontend drift | shared-crates rule (§1); parity checklists at gates A2/A3/A4 |
| Selection-mirroring precision | kept in tested Rust/wasm, not TypeScript |
| Upstream product-direction rejection | additive, droppable workspace members; slice-based PR series |
| Image bloat (syntect grammar bundle) | lazy-load grammar payload, measured in A5.4 |
| OpenCode/Hermes API drift | their spikes pinned to current docs; backends isolated behind the `Agent` trait |
