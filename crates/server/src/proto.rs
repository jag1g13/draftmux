//! The wire protocol, in one place: what the browser sends, what the server
//! sends back, and the shapes in between (`docs/web-port.md` §5).
//!
//! These are the server's own types, not aliases of the ones they mirror.
//! `draftmux-core` and `draftmux-agent` describe what the desktop needs, and
//! the browser's needs drift from that; owning the format here is what lets
//! one change without dragging the other. The mapping functions at the bottom
//! are the whole boundary — a field the browser needs has to be carried
//! across one of them on purpose.
//!
//! Every message is an internally tagged enum (`{"type": "loadText", …}`) with
//! camelCase fields, so a `switch` on `type` reads well in the client, and
//! every time is an RFC 3339 string: the server's clock is the one the page
//! renders from.
//!
//! The TypeScript the page compiles against is generated from these types into
//! `web/src/proto/` and checked in. `cargo test -p draftmux-server` regenerates
//! it, and CI fails when the checked-in files are stale.

use chrono::{DateTime, Utc};
use draftmux_agent::{self as agent, transcript};
use draftmux_core::{decorations, diff, outside, review, session};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A byte range in a draft's text, as `[start, end]`.
pub type Range = [usize; 2];

/// The same instant as the page sees it.
pub type Time = String;

/// The agent a draft runs on, fixed when it was created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Backend {
    Pi,
    Claude,
}

/// Where a draft is going, which decides how it previews and copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Target {
    Github,
    GithubFile,
    Slack,
    Rich,
    Plain,
}

/// Whether a draft is in the sidebar or archived out of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Active,
    Archived,
}

/// What the editor holds for one draft, and everything the session guards it
/// with. A client refuses to edit from an older `epoch` or `revision`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub draft_id: String,
    pub epoch: u64,
    pub revision: u64,
    /// Whether the draft's agent is working through a request.
    pub running: bool,
    pub meta: DraftMeta,
    /// The rows the chat shows, oldest first, so a tab that arrives late or
    /// reconnects has the conversation without replaying events.
    pub transcript: Vec<TranscriptItem>,
    pub review: Option<Review>,
}

/// A draft's `meta.json`, as far as the page needs it. Paths are strings, and
/// the settings it was created with stay out: the server reads those itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DraftMeta {
    pub id: String,
    /// What the sidebar and the header title the draft with: the stored
    /// title, or the first line of its text when none is stored.
    pub title: String,
    pub target: Target,
    pub cwd: String,
    pub backend: Backend,
    /// The session file it was handed off from, when it was.
    pub source: Option<String>,
    /// A draft started empty to write from scratch, deleted if left empty.
    pub blank: bool,
    pub status: Status,
    /// Whether the agent still has to be asked for the first draft.
    pub first_draft_pending: bool,
    /// The note the handing-off agent left.
    pub note: Option<String>,
    pub updated_at: Time,
}

/// One sidebar row, active or archived.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DraftRow {
    pub id: String,
    pub title: String,
    pub target: Target,
    pub cwd: String,
    pub status: Status,
    pub updated_at: Time,
    /// Whether its agent is working through a request right now.
    pub running: bool,
    /// Changes waiting to be kept or reverted in review mode.
    pub unreviewed: usize,
}

/// What the session tells the frontend to do, one at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum Effect {
    /// Show `text` in the editor as a fresh document.
    LoadText { epoch: u64, text: String },
    /// Replace the editor's text with `text` as one undoable edit.
    ReplaceText { epoch: u64, text: String },
    /// Replace `range` with `text` as one undoable edit, if the editor still
    /// holds the text of `epoch` and `revision`.
    ReplaceRange {
        epoch: u64,
        revision: u64,
        range: Range,
        text: String,
    },
    /// Replace the whole text with `text`, keeping the selection where the
    /// text around it is unchanged, if the editor still holds the text of
    /// `epoch` and `revision`.
    ReplaceAll {
        epoch: u64,
        revision: u64,
        text: String,
    },
    /// Ask which version to keep after a write from outside the editor.
    AskOutsideEdit(OutsideEdit),
    /// Send `text` to the agent. `saved` is the draft text it starts from, or
    /// why saving the draft first failed.
    Prompt { text: String, saved: Saved },
    /// Leave `text` in the composer for the user to send.
    Offer { text: String },
}

/// The draft text a prompt starts from, or why it couldn't be saved first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum Saved {
    Ok(String),
    Err(String),
}

/// The question of which version to keep after a write from outside, with the
/// file's text when it was asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OutsideEdit {
    /// What an answer names to refer to this question.
    pub id: String,
    /// The selection it belongs to; an answer for an older one is ignored.
    pub epoch: u64,
    pub disk: String,
}

/// The user's answer to an [`OutsideEdit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OutsideEditChoice {
    /// Take the file's version into the editor.
    UseNew,
    /// Save the editor's version over the file's.
    KeepMine,
    /// Closed without choosing.
    Dismissed,
}

/// One chat row, as the page draws it. An assistant row carries the Markdown it
/// streamed, which the preview renders the same way the desktop's chat does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum TranscriptItem {
    /// The user's message, and the selections sent with it.
    User {
        text: String,
        quotes: Vec<Quote>,
    },
    Assistant {
        markdown: String,
    },
    Tool(Tool),
    /// A turn that failed, or that the user stopped (`error` is none), or
    /// history that didn't load.
    Failure {
        error: Option<String>,
        retry: Option<Retry>,
    },
    Notice {
        text: String,
    },
    /// The summary a draft's session started from instead of its source's
    /// history, collapsed until the user expands it.
    Summary {
        text: String,
        expanded: bool,
    },
}

/// A selection sent with a message, as the composer's stack showed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub text: String,
    pub range: Range,
}

/// A tool call's row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub id: String,
    pub kind: ToolKind,
    pub status: ToolStatus,
    /// The result's text, or the partial output while it runs.
    pub output: String,
    /// The unified patch a finished edit made.
    pub patch: Option<String>,
    /// Lines added, and removed when that is known.
    pub stats: Option<Stats>,
    pub expanded: bool,
    /// Whether the finished tool reported a failure.
    pub is_error: bool,
}

/// The lines a tool changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub added: usize,
    pub removed: Option<usize>,
}

/// What a call ran, and the one detail its row names it by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ToolKind {
    Bash {
        command: String,
    },
    Read {
        path: String,
    },
    Edit {
        path: String,
    },
    /// The file a write made. Its content travels in the patch, not here.
    Write {
        path: String,
    },
    Grep {
        pattern: String,
    },
    Find {
        pattern: String,
    },
    Ls {
        path: String,
    },
    Other {
        name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ToolStatus {
    Running,
    Done,
    Stopped,
}

/// What a failed row offers to try again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum Retry {
    /// Sends the prompt again.
    Prompt { text: String },
    /// Asks for the session's history again.
    History,
}

/// The conversation as the agent holds it, for a page that wants the messages
/// rather than the folded rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct History {
    /// Messages the agent has already compacted away.
    pub earlier: usize,
    pub messages: Vec<Message>,
    /// The conversation's size in tokens as the model last saw it.
    pub context: Option<u64>,
}

/// One message of that conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum Message {
    User {
        text: String,
    },
    Assistant {
        text: String,
        tool_calls: Vec<ToolCall>,
        stop: Stop,
    },
    ToolResult {
        id: String,
        output: String,
        is_error: bool,
    },
    /// Earlier messages were replaced by a summary.
    Compacted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub id: String,
    pub kind: ToolKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum Stop {
    Completed,
    Aborted,
    /// The model failed, with its error message when it gave one.
    Error {
        message: Option<String>,
    },
}

/// A draft's review state: the two texts and where each change shows in each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    /// The text the changes under review started from.
    pub base: String,
    /// The text as it stands.
    pub text: String,
    pub hunks: Vec<Hunk>,
    pub decorations: Vec<Decoration>,
    /// Changes nobody has kept or reverted yet.
    pub unreviewed: usize,
    pub selected: Option<usize>,
}

/// One change: what it removed and added, and where each text shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Hunk {
    pub old: Range,
    pub new: Range,
    pub removed: String,
    pub added: String,
}

/// Where one side of a review shows part of a change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Decoration {
    pub side: Side,
    /// The change, by index in [`Review::hunks`].
    pub hunk: usize,
    pub range: Range,
    pub kind: DecorationKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    /// The old text, showing what was removed.
    Before,
    /// The new text, showing what was added.
    After,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum DecorationKind {
    Inserted,
    Deleted,
    /// Where a side shows none of a change's text: the change's place in it,
    /// an empty range.
    Point,
}

/// A model the picker offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub provider: String,
    pub id: String,
}

/// What a draft's agent says about itself, and how long the conversation has
/// become.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentState {
    pub models: Vec<Model>,
    /// The model the conversation is set to; none when the backend picks it.
    pub current: Option<Model>,
    /// The thinking level, as the backend names it.
    pub thinking: Option<String>,
    /// The id a run actually used, when it differs from `current`'s, such as
    /// what an alias resolved to.
    pub running: Option<String>,
    pub context_tokens: Option<u64>,
}

/// What one in-flight selection request is doing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum SelectionEvent {
    Started {
        id: String,
    },
    /// The rewrite of the whole selection, streamed.
    Preview {
        id: String,
        text: String,
    },
    /// One option's text, by index, streamed.
    Option {
        id: String,
        index: usize,
        text: String,
    },
    Done {
        id: String,
    },
    Failed {
        id: String,
        message: String,
    },
    /// Requests waiting behind the one in flight, so the popover can say so.
    Parked {
        count: usize,
    },
}

/// A sentence continuation at the cursor, streamed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum GhostEvent {
    Text {
        text: String,
    },
    /// Several continuations to choose from, when the model offered some.
    Options {
        options: Vec<String>,
    },
    Failed {
        message: String,
    },
}

/// Client to server, one WebSocket per tab. Every message but `Hello` and
/// `Ping` speaks for the draft the tab is subscribed to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum ClientMessage {
    /// The bearer token, the same one the `Authorization` header carries.
    Hello {
        token: String,
    },
    Subscribe {
        draft_id: String,
    },
    Unsubscribe,
    /// The editor's new text, with the revision it was typed from. An older
    /// `since_revision` is refused with a fresh [`Session`].
    Edited {
        since_revision: u64,
        text: String,
    },
    Answer {
        question: String,
        choice: OutsideEditChoice,
    },
    /// Send to the agent, with the selections attached as quotes.
    Send {
        text: String,
        quotes: Vec<String>,
    },
    Stop,
    Compact,
    SelectionStart {
        request: SelectionRequest,
    },
    SelectionCancel {
        id: String,
    },
    /// Ask for the warm fork a selection call needs, so the popover's first
    /// option doesn't pay for it.
    SelectionWarm {
        draft_id: String,
    },
    /// The user applied one of an option, which review tracks as that edit.
    Option {
        id: String,
        range: Range,
        text: String,
    },
    /// Start (`continuation`) or cancel a sentence completion.
    Ghost {
        continuation: bool,
    },
    Review {
        op: ReviewOp,
    },
    /// A preview checkbox click, by the task's path in the document.
    ToggleTask {
        path: Vec<usize>,
    },
    Settings {
        op: SettingsOp,
    },
    Ping,
}

/// What a selection call was asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SelectionRequest {
    pub id: String,
    /// The action's name, as the popover's menu offers it.
    pub action: String,
    pub range: Range,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ReviewOp {
    Keep,
    Finish,
    Revert,
    RestoreBefore,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(rename_all_fields = "camelCase")]
pub enum SettingsOp {
    Get,
    /// The whole settings document, as the page's form holds it. A1.6 defines
    /// its shape; until then it is whatever the page read out.
    Save {
        settings: serde_json::Value,
    },
}

/// Server to client. Every time is the server's, so a tab renders relative
/// times from the `now` it was given rather than its own clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum ServerMessage {
    /// The first frame after a socket opens.
    Welcome {
        now: Time,
        version: String,
    },
    /// The fields of a [`Session`], beside this tag: an internally tagged
    /// enum folds a newtype variant's payload into the message itself.
    Session(Box<Session>),
    /// One [`Effect`]. Nested rather than folded in, because an `Effect`
    /// carries its own `type`, and a variant named like one of this enum's
    /// would be impossible to tell apart otherwise.
    Effect {
        effect: Effect,
    },
    Drafts {
        rows: Vec<DraftRow>,
        archived: Vec<DraftRow>,
        now: Time,
    },
    /// The folded chat rows again, after a reconnect or a compaction.
    Transcript {
        items: Vec<TranscriptItem>,
    },
    /// One step of what a draft's agent reported.
    Agent {
        event: AgentEvent,
    },
    Selection {
        event: SelectionEvent,
    },
    Ghost {
        event: GhostEvent,
    },
    Models(AgentState),
    Toast {
        message: String,
    },
    Error {
        message: String,
    },
    Pong,
}

/// What a draft's agent reported, as the change it makes to a chat row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum AgentEvent {
    /// A run started, or settled; `aborted` says it was stopped.
    Run {
        started: bool,
        aborted: bool,
    },
    /// A model request failed and is tried again.
    Retrying {
        attempt: u32,
        max_attempts: u32,
        message: String,
    },
    /// More text of the streaming message; `ended` carries the final text,
    /// which replaces what streamed.
    Assistant {
        text: String,
        ended: bool,
    },
    ToolStarted(Tool),
    ToolOutput {
        id: String,
        output: String,
    },
    ToolFinished {
        id: String,
        result: ToolOutcome,
    },
    /// The conversation reached this many tokens as the model last saw it.
    Context {
        tokens: u64,
    },
    /// Compaction started, or ended with what it did.
    Compaction {
        started: bool,
        compacted: bool,
        tokens: Option<u64>,
        error: Option<String>,
    },
    /// The agent's process exited without being asked to. `failed_prompt` is
    /// the prompt whose run it interrupted, offered again by a retry.
    Crashed {
        message: String,
        failed_prompt: Option<String>,
    },
}

/// How a tool call ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutcome {
    pub output: String,
    pub is_error: bool,
    /// Milliseconds it ran, when the agent timed it.
    pub millis: Option<u64>,
    pub patch: Option<String>,
    /// Whether the tool changed the draft's file, so the editor reloads it.
    pub draft_write: bool,
}

/// A draft's `meta.json` as the wire carries it. `title` falls back to the
/// draft's own first line, which only its text can say, so that arrives as a
/// closure.
pub fn meta(draft: &draftmux_storage::Draft, display: impl FnOnce() -> String) -> DraftMeta {
    let meta = &draft.meta;
    DraftMeta {
        id: draft.id.clone(),
        title: title(&meta.title, display),
        target: target(meta.target),
        cwd: meta.cwd.display().to_string(),
        backend: match &meta.backend {
            draftmux_storage::Backend::Pi(_) => Backend::Pi,
            draftmux_storage::Backend::Claude(_) => Backend::Claude,
        },
        source: meta
            .source
            .as_ref()
            .map(|source| source.path.display().to_string()),
        blank: meta.blank,
        status: status(meta.status),
        first_draft_pending: meta.first_draft_pending,
        note: meta.note.clone(),
        updated_at: time(meta.updated_at),
    }
}

/// One sidebar row, with what only a running server knows: whose agent is
/// working and how many changes its review has waiting.
pub fn row(
    draft: &draftmux_storage::Draft,
    running: bool,
    unreviewed: usize,
    display: impl FnOnce() -> String,
) -> DraftRow {
    let meta = &draft.meta;
    DraftRow {
        id: draft.id.clone(),
        title: title(&meta.title, display),
        target: target(meta.target),
        cwd: meta.cwd.display().to_string(),
        status: status(meta.status),
        updated_at: time(meta.updated_at),
        running,
        unreviewed,
    }
}

/// The session's own state. `transcript` and `review` are filled in by the
/// callers that hold them; the session itself answers neither.
pub fn session(
    state: &session::Session,
    draft_id: &str,
    meta: DraftMeta,
    running: bool,
    review: Option<Review>,
) -> Session {
    Session {
        draft_id: draft_id.to_owned(),
        epoch: state.epoch().value(),
        revision: state.revision(),
        running,
        meta,
        transcript: Vec::new(),
        review,
    }
}

/// What the session asked the frontend to do.
pub fn effect(effect: &session::Effect) -> Effect {
    match effect {
        session::Effect::LoadText { epoch, text } => Effect::LoadText {
            epoch: epoch.value(),
            text: text.clone(),
        },
        session::Effect::ReplaceText { epoch, text } => Effect::ReplaceText {
            epoch: epoch.value(),
            text: text.clone(),
        },
        session::Effect::ReplaceRange {
            epoch,
            revision,
            range,
            text,
        } => Effect::ReplaceRange {
            epoch: epoch.value(),
            revision: *revision,
            range: [range.start, range.end],
            text: text.clone(),
        },
        session::Effect::ReplaceAll {
            epoch,
            revision,
            text,
        } => Effect::ReplaceAll {
            epoch: epoch.value(),
            revision: *revision,
            text: text.clone(),
        },
        session::Effect::AskOutsideEdit(question) => Effect::AskOutsideEdit(OutsideEdit {
            id: question.id().to_owned(),
            epoch: question.epoch().value(),
            disk: question.disk().to_owned(),
        }),
        session::Effect::Prompt { text, saved } => Effect::Prompt {
            text: text.clone(),
            saved: match saved {
                Ok(saved) => Saved::Ok(saved.clone()),
                Err(err) => Saved::Err(err.clone()),
            },
        },
        session::Effect::Offer(text) => Effect::Offer { text: text.clone() },
    }
}

/// The user's answer, as the session takes it.
pub fn choice(choice: OutsideEditChoice) -> outside::Choice {
    match choice {
        OutsideEditChoice::UseNew => outside::Choice::UseNew,
        OutsideEditChoice::KeepMine => outside::Choice::KeepMine,
        OutsideEditChoice::Dismissed => outside::Choice::Dismissed,
    }
}

/// One folded chat row. The transcript keeps an assistant's text parsed into a
/// document, so `markdown` says what that document was made from.
pub fn item(item: &transcript::Item, markdown: impl FnOnce() -> Option<String>) -> TranscriptItem {
    match item {
        transcript::Item::User { text, quotes } => TranscriptItem::User {
            text: text.clone(),
            quotes: quotes
                .iter()
                .map(|quote| Quote {
                    text: quote.text.clone(),
                    range: [quote.range.start, quote.range.end],
                })
                .collect(),
        },
        transcript::Item::Assistant { .. } => TranscriptItem::Assistant {
            markdown: markdown().unwrap_or_default(),
        },
        transcript::Item::Tool(tool) => TranscriptItem::Tool(tool_row(tool)),
        transcript::Item::Failure { error, retry } => TranscriptItem::Failure {
            error: error.clone(),
            retry: retry.as_ref().map(|retry| match retry {
                transcript::Retry::Prompt(text) => Retry::Prompt { text: text.clone() },
                transcript::Retry::History => Retry::History,
            }),
        },
        transcript::Item::Notice(text) => TranscriptItem::Notice { text: text.clone() },
        transcript::Item::Summary { text, expanded } => TranscriptItem::Summary {
            text: text.clone(),
            expanded: *expanded,
        },
    }
}

/// A tool's chat row, from the transcript's record of it.
pub fn tool_row(tool: &transcript::Tool) -> Tool {
    let (status, is_error) = match tool.status {
        transcript::ToolStatus::Running { .. } => (ToolStatus::Running, false),
        transcript::ToolStatus::Done { is_error, .. } => (ToolStatus::Done, is_error),
        transcript::ToolStatus::Stopped => (ToolStatus::Stopped, false),
    };
    Tool {
        id: tool.id.clone(),
        kind: tool_kind(&tool.kind),
        status,
        output: tool.output.clone(),
        patch: tool.patch.clone(),
        stats: tool.stats.map(|(added, removed)| Stats { added, removed }),
        expanded: tool.expanded,
        is_error,
    }
}

/// What a call ran, by name and what it touched.
pub fn tool_kind(kind: &agent::ToolKind) -> ToolKind {
    match kind {
        agent::ToolKind::Bash { command } => ToolKind::Bash {
            command: command.clone(),
        },
        agent::ToolKind::Read { path } => ToolKind::Read { path: path.clone() },
        agent::ToolKind::Edit { path } => ToolKind::Edit { path: path.clone() },
        // The row names the file; what was written is in the patch.
        agent::ToolKind::Write { path, .. } => ToolKind::Write { path: path.clone() },
        agent::ToolKind::Grep { pattern } => ToolKind::Grep {
            pattern: pattern.clone(),
        },
        agent::ToolKind::Find { pattern } => ToolKind::Find {
            pattern: pattern.clone(),
        },
        agent::ToolKind::Ls { path } => ToolKind::Ls { path: path.clone() },
        agent::ToolKind::Other { name } => ToolKind::Other { name: name.clone() },
    }
}

/// What an agent event changes in the chat. `None` for the events that only
/// mark a boundary the folded rows already carry.
pub fn agent_event(event: &agent::Event) -> Option<AgentEvent> {
    match event {
        agent::Event::RunStarted => Some(AgentEvent::Run {
            started: true,
            aborted: false,
        }),
        agent::Event::RunSettled { aborted } => Some(AgentEvent::Run {
            started: false,
            aborted: *aborted,
        }),
        agent::Event::Retrying {
            attempt,
            max_attempts,
            error,
        } => Some(AgentEvent::Retrying {
            attempt: *attempt,
            max_attempts: *max_attempts,
            message: error.clone(),
        }),
        // The user's echo and the start of an assistant message are rows the
        // transcript snapshot carries; the stream only adds their text.
        agent::Event::UserMessage(_)
        | agent::Event::AssistantStarted
        | agent::Event::AssistantBlock
        | agent::Event::Ready(_) => None,
        agent::Event::AssistantText(text) => Some(AgentEvent::Assistant {
            text: text.clone(),
            ended: false,
        }),
        agent::Event::AssistantEnded { text, .. } => Some(AgentEvent::Assistant {
            text: text.clone(),
            ended: true,
        }),
        agent::Event::ToolStarted(call) => Some(AgentEvent::ToolStarted(Tool {
            id: call.id.clone(),
            kind: tool_kind(&call.kind),
            status: ToolStatus::Running,
            output: String::new(),
            patch: None,
            stats: None,
            expanded: false,
            is_error: false,
        })),
        agent::Event::ToolOutput { id, output } => Some(AgentEvent::ToolOutput {
            id: id.clone(),
            output: output.clone(),
        }),
        agent::Event::ToolFinished {
            id,
            result,
            draft_write,
        } => Some(AgentEvent::ToolFinished {
            id: id.clone(),
            result: ToolOutcome {
                output: result.output.clone(),
                is_error: result.is_error,
                millis: result.duration.map(|d| d.as_millis() as u64),
                patch: result.patch.clone(),
                draft_write: *draft_write,
            },
        }),
        agent::Event::Context(tokens) => Some(AgentEvent::Context { tokens: *tokens }),
        agent::Event::CompactionStarted => Some(AgentEvent::Compaction {
            started: true,
            compacted: false,
            tokens: None,
            error: None,
        }),
        agent::Event::CompactionEnded {
            compacted,
            tokens,
            error,
        } => Some(AgentEvent::Compaction {
            started: false,
            compacted: *compacted,
            tokens: *tokens,
            error: error.clone(),
        }),
        agent::Event::Crashed {
            error,
            failed_prompt,
        } => Some(AgentEvent::Crashed {
            message: error.clone(),
            failed_prompt: failed_prompt.clone(),
        }),
    }
}

/// What the agent's model and thinking state amount to for the picker, with
/// the models it offered and the conversation's size.
pub fn agent_state(
    state: &agent::State,
    models: Vec<Model>,
    context_tokens: Option<u64>,
) -> AgentState {
    AgentState {
        models,
        current: state.model.as_ref().map(model),
        thinking: state.thinking.clone(),
        running: state.running.clone(),
        context_tokens,
    }
}

/// A model the picker can name.
pub fn model(model: &agent::Model) -> Model {
    Model {
        provider: model.provider.clone(),
        id: model.id.clone(),
    }
}

/// The conversation as the agent holds it.
pub fn history(history: &agent::History) -> History {
    History {
        earlier: history.earlier,
        context: history.context,
        messages: history.messages.iter().map(message).collect(),
    }
}

fn message(message: &agent::Message) -> Message {
    match message {
        agent::Message::User(text) => Message::User { text: text.clone() },
        agent::Message::Assistant {
            text,
            tool_calls,
            stop,
        } => Message::Assistant {
            text: text.clone(),
            tool_calls: tool_calls
                .iter()
                .map(|call| ToolCall {
                    id: call.id.clone(),
                    kind: tool_kind(&call.kind),
                })
                .collect(),
            stop: match stop {
                agent::Stop::Completed => Stop::Completed,
                agent::Stop::Aborted => Stop::Aborted,
                agent::Stop::Error(message) => Stop::Error {
                    message: message.clone(),
                },
            },
        },
        agent::Message::ToolResult { id, result } => Message::ToolResult {
            id: id.clone(),
            output: result.output.clone(),
            is_error: result.is_error,
        },
        agent::Message::Compacted => Message::Compacted,
    }
}

/// The review state, as the redline columns need it.
pub fn review_of(
    compared: &review::Compared,
    unreviewed: usize,
    selected: Option<usize>,
) -> Review {
    Review {
        base: compared.base.clone(),
        text: compared.text.clone(),
        hunks: compared.comparison.hunks.iter().map(hunk).collect(),
        decorations: compared
            .decorations
            .iter()
            .map(|decoration| Decoration {
                side: match decoration.side {
                    decorations::Side::Before => Side::Before,
                    decorations::Side::After => Side::After,
                },
                hunk: decoration.hunk,
                range: [decoration.range.start, decoration.range.end],
                kind: match decoration.kind {
                    decorations::DecorationKind::Inserted => DecorationKind::Inserted,
                    decorations::DecorationKind::Deleted => DecorationKind::Deleted,
                    decorations::DecorationKind::Point => DecorationKind::Point,
                },
            })
            .collect(),
        unreviewed,
        selected,
    }
}

fn hunk(hunk: &diff::Hunk) -> Hunk {
    Hunk {
        old: [hunk.old.start, hunk.old.end],
        new: [hunk.new.start, hunk.new.end],
        removed: hunk.removed.clone(),
        added: hunk.added.clone(),
    }
}

/// The first frame of a socket.
pub fn welcome(version: &str, now: DateTime<Utc>) -> ServerMessage {
    ServerMessage::Welcome {
        now: time(now),
        version: version.to_owned(),
    }
}

/// The title the sidebar shows: the stored one, or what the draft's text
/// starts with.
fn title(stored: &str, display: impl FnOnce() -> String) -> String {
    if stored.is_empty() {
        display()
    } else {
        stored.to_owned()
    }
}

fn target(target: draftmux_storage::Target) -> Target {
    match target {
        draftmux_storage::Target::Github => Target::Github,
        draftmux_storage::Target::GithubFile => Target::GithubFile,
        draftmux_storage::Target::Slack => Target::Slack,
        draftmux_storage::Target::Rich => Target::Rich,
        draftmux_storage::Target::Plain => Target::Plain,
    }
}

fn status(status: draftmux_storage::Status) -> Status {
    match status {
        draftmux_storage::Status::Active => Status::Active,
        draftmux_storage::Status::Archived => Status::Archived,
    }
}

fn time(now: DateTime<Utc>) -> Time {
    now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[cfg(test)]
mod proto_round_trips {
    use super::*;

    /// Every DTO survives its own JSON, and the TypeScript generator runs over
    /// it, in one place.
    fn there_and_back<T>(value: &T)
    where
        T: Serialize + std::fmt::Debug + PartialEq,
        T: for<'de> Deserialize<'de>,
    {
        let json = serde_json::to_string(value).unwrap();
        assert_eq!(&serde_json::from_str::<T>(&json).unwrap(), value, "{json}");
    }

    const META: &str = r#"{
        "id":"0123456789ab","title":"PR","target":"githubFile","cwd":"/tmp/repo",
        "backend":"claude","source":null,"blank":false,"status":"archived",
        "firstDraftPending":true,"note":null,"updatedAt":"2026-12-01T10:00:00Z"
    }"#;

    #[test]
    fn proto_every_dto_survives_the_wire() {
        there_and_back(&Backend::Claude);
        there_and_back(&Target::GithubFile);
        there_and_back(&Status::Archived);
        there_and_back(&OutsideEditChoice::Dismissed);
        there_and_back(&Saved::Ok("draft text".into()));

        there_and_back(&Session {
            draft_id: "d1".into(),
            epoch: 4,
            revision: 9,
            running: true,
            meta: serde_json::from_str(META).unwrap(),
            transcript: vec![TranscriptItem::Notice {
                text: "ready".into(),
            }],
            review: None,
        });

        there_and_back(&Model {
            provider: "anthropic".into(),
            id: "claude".into(),
        });
        there_and_back(&AgentState {
            models: vec![Model {
                provider: "openai".into(),
                id: "gpt".into(),
            }],
            current: None,
            thinking: Some("low".into()),
            running: Some("gpt-alias".into()),
            context_tokens: Some(20_000),
        });

        there_and_back(&Effect::ReplaceAll {
            epoch: 1,
            revision: 2,
            text: "new".into(),
        });
        there_and_back(&OutsideEdit {
            id: "q1".into(),
            epoch: 1,
            disk: "disk".into(),
        });

        for kind in [
            ToolKind::Bash {
                command: "ls".into(),
            },
            ToolKind::Read {
                path: "/tmp/x".into(),
            },
            ToolKind::Edit {
                path: "/tmp/x".into(),
            },
            ToolKind::Write {
                path: "/tmp/x".into(),
            },
            ToolKind::Grep {
                pattern: "fn".into(),
            },
            ToolKind::Find {
                pattern: "todo".into(),
            },
            ToolKind::Ls {
                path: "/tmp".into(),
            },
            ToolKind::Other {
                name: "custom".into(),
            },
        ] {
            there_and_back(&kind);
        }
        for status in [ToolStatus::Running, ToolStatus::Done, ToolStatus::Stopped] {
            there_and_back(&status);
        }
        there_and_back(&Stats {
            added: 4,
            removed: None,
        });
        there_and_back(&Tool {
            id: "t1".into(),
            kind: ToolKind::Read {
                path: "/tmp/x".into(),
            },
            status: ToolStatus::Running,
            output: "partial".into(),
            patch: None,
            stats: None,
            expanded: true,
            is_error: false,
        });
        there_and_back(&ToolOutcome {
            output: "done".into(),
            is_error: true,
            millis: Some(90),
            patch: Some("patch".into()),
            draft_write: false,
        });

        for item in [
            TranscriptItem::Assistant {
                markdown: "# hi".into(),
            },
            TranscriptItem::Failure {
                error: Some("gone".into()),
                retry: Some(Retry::History),
            },
            TranscriptItem::Notice {
                text: "notice".into(),
            },
            TranscriptItem::Summary {
                text: "summary".into(),
                expanded: true,
            },
        ] {
            there_and_back(&item);
        }
        there_and_back(&Retry::Prompt {
            text: "try again".into(),
        });
        for message in [
            Message::User { text: "hi".into() },
            Message::ToolResult {
                id: "t1".into(),
                output: "out".into(),
                is_error: true,
            },
            Message::Compacted,
        ] {
            there_and_back(&message);
        }

        there_and_back(&Hunk {
            old: [0, 1],
            new: [0, 2],
            removed: "a".into(),
            added: "ab".into(),
        });
        there_and_back(&Side::After);
        there_and_back(&DecorationKind::Deleted);
        there_and_back(&Decoration {
            side: Side::Before,
            hunk: 1,
            range: [0, 1],
            kind: DecorationKind::Point,
        });

        for event in [
            AgentEvent::Run {
                started: true,
                aborted: false,
            },
            AgentEvent::Retrying {
                attempt: 1,
                max_attempts: 3,
                message: "rate limited".into(),
            },
            AgentEvent::Assistant {
                text: "hello".into(),
                ended: true,
            },
            AgentEvent::ToolStarted(Tool {
                id: "t1".into(),
                kind: ToolKind::Bash {
                    command: "ls".into(),
                },
                status: ToolStatus::Running,
                output: String::new(),
                patch: None,
                stats: None,
                expanded: false,
                is_error: false,
            }),
            AgentEvent::ToolOutput {
                id: "t1".into(),
                output: "file".into(),
            },
            AgentEvent::Context { tokens: 50 },
            AgentEvent::Compaction {
                started: false,
                compacted: true,
                tokens: Some(10),
                error: None,
            },
            AgentEvent::Crashed {
                message: "exited".into(),
                failed_prompt: Some("prompt".into()),
            },
        ] {
            there_and_back(&event);
        }

        for event in [
            SelectionEvent::Started { id: "s1".into() },
            SelectionEvent::Preview {
                id: "s1".into(),
                text: "rewritten".into(),
            },
            SelectionEvent::Option {
                id: "s1".into(),
                index: 2,
                text: "option".into(),
            },
            SelectionEvent::Done { id: "s1".into() },
            SelectionEvent::Failed {
                id: "s1".into(),
                message: "nope".into(),
            },
            SelectionEvent::Parked { count: 1 },
        ] {
            there_and_back(&event);
        }
        for event in [
            GhostEvent::Text { text: "go".into() },
            GhostEvent::Options {
                options: vec!["one".into(), "two".into()],
            },
            GhostEvent::Failed {
                message: "offline".into(),
            },
        ] {
            there_and_back(&event);
        }

        for message in [
            ServerMessage::Welcome {
                now: "2026-12-01T10:00:00Z".into(),
                version: "1".into(),
            },
            ServerMessage::Session(Box::new(Session {
                draft_id: "d1".into(),
                epoch: 4,
                revision: 9,
                running: false,
                meta: serde_json::from_str(META).unwrap(),
                transcript: Vec::new(),
                review: None,
            })),
            ServerMessage::Effect {
                effect: Effect::Offer {
                    text: "offer".into(),
                },
            },
            ServerMessage::Drafts {
                rows: vec![],
                archived: vec![],
                now: "2026-12-01T10:00:00Z".into(),
            },
            ServerMessage::Transcript { items: vec![] },
            ServerMessage::Agent {
                event: AgentEvent::Run {
                    started: false,
                    aborted: true,
                },
            },
            ServerMessage::Selection {
                event: SelectionEvent::Done { id: "s1".into() },
            },
            ServerMessage::Ghost {
                event: GhostEvent::Text { text: "go".into() },
            },
            ServerMessage::Models(AgentState {
                models: vec![],
                current: None,
                thinking: None,
                running: None,
                context_tokens: None,
            }),
            ServerMessage::Toast {
                message: "saved".into(),
            },
            ServerMessage::Error {
                message: "bad".into(),
            },
            ServerMessage::Pong,
        ] {
            there_and_back(&message);
        }

        there_and_back(&ClientMessage::Hello { token: "t".into() });
        there_and_back(&ClientMessage::Subscribe {
            draft_id: "d".into(),
        });
        there_and_back(&ClientMessage::Unsubscribe);
        there_and_back(&ClientMessage::Edited {
            since_revision: 8,
            text: "typed".into(),
        });
        there_and_back(&ClientMessage::Answer {
            question: "q".into(),
            choice: OutsideEditChoice::UseNew,
        });
        there_and_back(&ClientMessage::Send {
            text: "ask".into(),
            quotes: vec!["quote".into()],
        });
        there_and_back(&ClientMessage::Stop);
        there_and_back(&ClientMessage::Compact);
        there_and_back(&ClientMessage::SelectionStart {
            request: SelectionRequest {
                id: "s".into(),
                action: "fix".into(),
                range: [0, 1],
                text: "x".into(),
            },
        });
        there_and_back(&ClientMessage::SelectionCancel { id: "s".into() });
        there_and_back(&ClientMessage::SelectionWarm {
            draft_id: "d".into(),
        });
        there_and_back(&ClientMessage::Option {
            id: "o".into(),
            range: [0, 1],
            text: "replacement".into(),
        });
        there_and_back(&ClientMessage::Ghost { continuation: true });
        there_and_back(&ClientMessage::Review {
            op: ReviewOp::RestoreBefore,
        });
        there_and_back(&ClientMessage::ToggleTask { path: vec![2, 0] });
        there_and_back(&ClientMessage::Ping);
    }

    #[test]
    fn proto_wire_names_are_the_ones_the_client_switches_on() {
        // The one place the tags are pinned: rename one and this fails before
        // a browser sees it.
        let effect = Effect::ReplaceRange {
            epoch: 3,
            revision: 7,
            range: [2, 9],
            text: "pi".into(),
        };
        assert_eq!(
            serde_json::to_string(&effect).unwrap(),
            r#"{"type":"replaceRange","epoch":3,"revision":7,"range":[2,9],"text":"pi"}"#
        );
        let message = ClientMessage::SelectionStart {
            request: SelectionRequest {
                id: "a".into(),
                action: "shorter".into(),
                range: [0, 4],
                text: "text".into(),
            },
        };
        assert_eq!(
            serde_json::to_string(&message).unwrap(),
            r#"{"type":"selectionStart","request":{"id":"a","action":"shorter","range":[0,4],"text":"text"}}"#
        );
        assert_eq!(
            serde_json::to_string(&ClientMessage::Subscribe {
                draft_id: "d1".into()
            })
            .unwrap(),
            r#"{"type":"subscribe","draftId":"d1"}"#
        );
        assert_eq!(
            serde_json::to_string(&ServerMessage::Pong).unwrap(),
            r#"{"type":"pong"}"#
        );
        // What a payload looks like folded into its message, and what an
        // `Effect` looks like nested, keeping its own tag.
        let message = ServerMessage::Toast {
            message: "saved".into(),
        };
        assert_eq!(
            serde_json::to_string(&message).unwrap(),
            r#"{"type":"toast","message":"saved"}"#
        );
        assert_eq!(
            serde_json::to_string(&ServerMessage::Effect {
                effect: Effect::Offer { text: "hi".into() }
            })
            .unwrap(),
            r#"{"type":"effect","effect":{"type":"offer","text":"hi"}}"#
        );
        there_and_back(&message);
        assert_eq!(
            serde_json::to_string(&Saved::Err("disk full".into())).unwrap(),
            r#"{"err":"disk full"}"#
        );
        assert_eq!(
            serde_json::to_string(&Target::GithubFile).unwrap(),
            r#""githubFile""#
        );
        there_and_back(&effect);
        there_and_back(&message);
    }

    #[test]
    fn proto_meta_and_rows_survive_the_wire() {
        let meta: DraftMeta = serde_json::from_str(META).unwrap();
        there_and_back(&meta);
        assert_eq!(meta.target, Target::GithubFile);
        assert_eq!(meta.status, Status::Archived);
        let row = DraftRow {
            id: meta.id.clone(),
            title: meta.title.clone(),
            target: meta.target,
            cwd: meta.cwd.clone(),
            status: meta.status,
            updated_at: meta.updated_at.clone(),
            running: true,
            unreviewed: 2,
        };
        there_and_back(&row);
    }

    #[test]
    fn proto_chat_and_review_records_survive_the_wire() {
        there_and_back(&TranscriptItem::Tool(Tool {
            id: "t1".into(),
            kind: ToolKind::Edit {
                path: "draft.md".into(),
            },
            status: ToolStatus::Done,
            output: "ok".into(),
            patch: Some("--- a".into()),
            stats: Some(Stats {
                added: 3,
                removed: Some(1),
            }),
            expanded: false,
            is_error: true,
        }));
        there_and_back(&TranscriptItem::User {
            text: "shorter please".into(),
            quotes: vec![Quote {
                text: "the first line".into(),
                range: [0, 14],
            }],
        });
        there_and_back(&Review {
            base: "old".into(),
            text: "new".into(),
            hunks: vec![Hunk {
                old: [0, 3],
                new: [0, 3],
                removed: "old".into(),
                added: "new".into(),
            }],
            decorations: vec![Decoration {
                side: Side::After,
                hunk: 0,
                range: [0, 3],
                kind: DecorationKind::Inserted,
            }],
            unreviewed: 1,
            selected: Some(0),
        });
        there_and_back(&History {
            earlier: 2,
            context: Some(1200),
            messages: vec![
                Message::User { text: "hi".into() },
                Message::Assistant {
                    text: "hello".into(),
                    tool_calls: vec![ToolCall {
                        id: "t1".into(),
                        kind: ToolKind::Bash {
                            command: "ls".into(),
                        },
                    }],
                    stop: Stop::Error {
                        message: Some("boom".into()),
                    },
                },
                Message::ToolResult {
                    id: "t1".into(),
                    output: "files".into(),
                    is_error: false,
                },
                Message::Compacted,
            ],
        });
    }

    #[test]
    fn proto_effects_map_from_what_the_session_emits() {
        let epoch = session::Epoch::default();
        let from = session::Effect::Prompt {
            text: "write the first draft".into(),
            saved: Err("the draft didn't save".into()),
        };
        assert_eq!(
            effect(&from),
            Effect::Prompt {
                text: "write the first draft".into(),
                saved: Saved::Err("the draft didn't save".into()),
            }
        );
        // Built from core's own JSON, so the mapping is pinned to what
        // `Session` actually emits rather than to a test-only constructor.
        let ask: session::Effect =
            serde_json::from_str(r#"{"AskOutsideEdit":{"epoch":1,"id":"q1","disk":"on disk"}}"#)
                .unwrap();
        let Effect::AskOutsideEdit(question) = effect(&ask) else {
            panic!("not the outside-edit question: {ask:?}");
        };
        there_and_back(&effect(&ask));
        assert_eq!(
            (question.id.as_str(), question.disk.as_str()),
            ("q1", "on disk")
        );
        assert_eq!(question.epoch, 1);
        let _ = epoch.value();
        assert_eq!(
            choice(OutsideEditChoice::KeepMine),
            outside::Choice::KeepMine
        );
    }

    #[test]
    fn proto_agent_events_fold_to_one_row_change_each() {
        let event = agent::Event::ToolFinished {
            id: "t1".into(),
            result: agent::ToolResult {
                output: "ok".into(),
                is_error: true,
                duration: Some(std::time::Duration::from_millis(1500)),
                patch: None,
            },
            draft_write: true,
        };
        assert_eq!(
            agent_event(&event),
            Some(AgentEvent::ToolFinished {
                id: "t1".into(),
                result: ToolOutcome {
                    output: "ok".into(),
                    is_error: true,
                    millis: Some(1500),
                    patch: None,
                    draft_write: true,
                },
            })
        );
        // The boundaries the folded rows already carry say nothing on the wire.
        assert_eq!(agent_event(&agent::Event::AssistantStarted), None);
        there_and_back(&agent::Event::Ready(agent::State {
            model: None,
            thinking: None,
            running: None,
        }));
    }

    #[test]
    fn proto_unknown_variants_are_errors_not_silence() {
        // A client that sends a variant this server doesn't have fails here,
        // rather than being taken for something else.
        let err = serde_json::from_str::<ClientMessage>(r#"{"type":"hug"}"#).unwrap_err();
        assert!(err.to_string().contains("hug"), "{err}");
        // And a server that adds one leaves the old clients on their own type,
        // because the tag is checked before the payload.
        assert!(serde_json::from_str::<ServerMessage>(r#"{"type":"drafts"}"#).is_err());
    }

    #[test]
    fn proto_settings_op_carries_whatever_the_page_read_out() {
        there_and_back(&ClientMessage::Settings {
            op: SettingsOp::Save {
                settings: serde_json::json!({"defaults": {"target": "slack"}}),
            },
        });
        there_and_back(&ClientMessage::Settings {
            op: SettingsOp::Get,
        });
    }
}

#[cfg(test)]
mod proto_bindings {
    use super::*;

    /// The TypeScript the page compiles against is generated here and checked
    /// in, so CI only has to ask whether it is still what these types say.
    ///
    /// Large integers bind to `number`, not ts-rs's default `bigint`: the page
    /// reads all of these out of `JSON.parse`, which answers with a number, and
    /// no count in the protocol needs more than IEEE-754 gives.
    #[test]
    fn proto_bindings_regenerate_into_the_page() {
        let bindings = ts_rs::Config::new()
            .with_large_int("number")
            .with_out_dir("../../web/src/proto");
        // The two roots cover everything a socket carries; the conversation
        // record travels nowhere else, so it is exported beside them.
        for exported in [
            ServerMessage::export_all(&bindings),
            ClientMessage::export_all(&bindings),
            History::export_all(&bindings),
        ] {
            exported.unwrap();
        }
    }
}
