//! The session actor: the only thread that touches one draft's core session.
//!
//! A browser tab is a client, not the process that owns the state. The actor
//! therefore does what the desktop's `Chrome::apply` does — carry out effects
//! in order, feed the loaded text back into the session, arm the autosave
//! deadline — and broadcasts the same effects over the socket hub instead of
//! writing to a gpui editor.
//!
//! `core::Session` is synchronous and owns its own file watches, so it runs on
//! a dedicated OS thread per draft. The mailbox is the only way into it; new
//! mail interrupts the autosave park exactly as a gpui timer task is replaced.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use draftmux_agent as agent;
use draftmux_core::{
    outside,
    session::{self, Epoch, Outcome, Session},
    text::normalize_line_endings,
};
use draftmux_storage::Store;
use tokio::sync::mpsc::UnboundedSender;

use crate::proto::{self, ClientMessage, ServerMessage};

/// How often the selected draft's file is checked for outside edits. The
/// desktop uses the same interval in `file_watch.rs`.
const OUTSIDE_POLL: Duration = Duration::from_secs(1);
/// The request a handed-off agent makes when it is ready for its first draft.
const FIRST_DRAFT_PROMPT: &str = "Write the first draft of the message from our conversation.";

/// The per-draft actor handles the WebSocket layer forwards protocol messages
/// to.
#[derive(Clone)]
pub struct Hub {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    actors: Mutex<HashMap<String, Sender<Mail>>>,
}

/// One subscriber's side of the hub. The id lets an actor remove the exact tab
/// whose socket closed, while leaving the other tabs on the same draft alone.
#[derive(Clone)]
pub struct Subscriber {
    pub id: u64,
    pub sender: UnboundedSender<ServerMessage>,
}

/// What the actor thread can receive. This is private: callers use the methods
/// on [`Hub`], which name the protocol-level action instead of actor internals.
enum Mail {
    Subscribed {
        subscriber: Subscriber,
    },
    Unsubscribed {
        id: u64,
    },
    Client {
        subscriber: u64,
        message: ClientMessage,
    },
    AgentEvent(agent::Event),
    FirstDraftReady {
        prompt: String,
    },
    PromptAccepted,
}

impl Hub {
    pub fn new(store: Store) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                actors: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Subscribes a socket to draft `draft_id`, starting its actor if this is
    /// the first tab for that draft.
    pub fn subscribe(&self, draft_id: &str, subscriber: Subscriber) -> anyhow::Result<()> {
        self.mailbox(draft_id)?
            .send(Mail::Subscribed { subscriber })
            .map_err(|_| anyhow::anyhow!("the session for {draft_id} has stopped"))
    }

    /// Removes one subscriber when its socket closes.
    pub fn unsubscribe(&self, draft_id: &str, id: u64) -> anyhow::Result<()> {
        self.mailbox(draft_id)?
            .send(Mail::Unsubscribed { id })
            .map_err(|_| anyhow::anyhow!("the session for {draft_id} has stopped"))
    }

    /// Forwards a client message to the draft's actor.
    pub fn forward(
        &self,
        draft_id: &str,
        subscriber: u64,
        message: ClientMessage,
    ) -> anyhow::Result<()> {
        self.mailbox(draft_id)?
            .send(Mail::Client {
                subscriber,
                message,
            })
            .map_err(|_| anyhow::anyhow!("the session for {draft_id} has stopped"))
    }

    /// Routes one agent event, mirroring the chat actor's draft-write handling.
    pub fn agent_event(&self, draft_id: &str, event: agent::Event) -> anyhow::Result<()> {
        self.mailbox(draft_id)?
            .send(Mail::AgentEvent(event))
            .map_err(|_| anyhow::anyhow!("the session for {draft_id} has stopped"))
    }

    /// Records that a handed-off draft's agent is ready for its first draft.
    pub fn first_draft_ready(&self, draft_id: &str, prompt: String) -> anyhow::Result<()> {
        self.mailbox(draft_id)?
            .send(Mail::FirstDraftReady { prompt })
            .map_err(|_| anyhow::anyhow!("the session for {draft_id} has stopped"))
    }

    /// Records that the draft's agent accepted a prompt.
    pub fn prompt_accepted(&self, draft_id: &str) -> anyhow::Result<()> {
        self.mailbox(draft_id)?
            .send(Mail::PromptAccepted)
            .map_err(|_| anyhow::anyhow!("the session for {draft_id} has stopped"))
    }

    /// Returns the mailbox for `draft_id`, starting its thread the first time.
    fn mailbox(&self, draft_id: &str) -> anyhow::Result<Sender<Mail>> {
        let mut actors = self.inner.actors.lock().expect("the actor map is poisoned");
        if let Some(mailbox) = actors.get(draft_id) {
            return Ok(mailbox.clone());
        }

        let store = self.inner.store.clone();
        let draft_id = draft_id.to_owned();
        let thread_draft_id = draft_id.clone();
        let (sender, receiver) = channel();
        std::thread::Builder::new()
            .name(format!("draftmux-session {draft_id}"))
            .spawn(move || {
                Actor::new(store, thread_draft_id).run(receiver);
            })
            .map_err(|err| anyhow::anyhow!("starting the session actor for {draft_id}: {err:#}"))?;
        actors.insert(draft_id.clone(), sender.clone());
        Ok(sender)
    }
}

struct Actor {
    draft_id: String,
    session: Session,
    subscribers: Vec<Subscriber>,
    /// The armed autosave wake: the epoch it was armed in, and when it fires.
    autosave: Option<(Epoch, Instant)>,
    outside_due: Instant,
    /// The open outside-edit question. The browser answers with only its id, so
    /// the actor keeps the original question for `Session::answer`.
    question: Option<outside::Question>,
}

impl Actor {
    fn new(store: Store, draft_id: String) -> Self {
        Self {
            draft_id,
            session: Session::new(store),
            subscribers: Vec::new(),
            autosave: None,
            outside_due: Instant::now() + OUTSIDE_POLL,
            question: None,
        }
    }

    fn run(mut self, mailbox: Receiver<Mail>) {
        loop {
            let now = Instant::now();
            let mut due = self.outside_due;
            if let Some((_, autosave)) = self.autosave {
                due = due.min(autosave);
            }

            match mailbox.recv_timeout(due.saturating_duration_since(now)) {
                Ok(mail) => self.handle(mail),
                Err(RecvTimeoutError::Timeout) => {
                    let now = Instant::now();
                    if let Some((epoch, deadline)) = self.autosave
                        && deadline <= now
                    {
                        self.wake(epoch, now);
                    } else if self.outside_due <= now {
                        self.check_outside();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }

        if let Err(err) = self.session.flush() {
            tracing::warn!(
                draft_id = %self.draft_id,
                "saving the draft as its actor stopped: {err:#}"
            );
        }
    }

    fn handle(&mut self, mail: Mail) {
        match mail {
            Mail::Subscribed { subscriber } => {
                let id = subscriber.id;
                let first = self.subscribers.is_empty();
                self.subscribers.push(subscriber);
                if first {
                    self.select();
                } else {
                    self.resync(id);
                }
            }
            Mail::Unsubscribed { id } => {
                self.subscribers.retain(|subscriber| subscriber.id != id);
            }
            Mail::Client {
                subscriber,
                message,
            } => self.client(subscriber, message),
            Mail::AgentEvent(event) => self.agent_event(event),
            Mail::FirstDraftReady { prompt } => {
                let outcome = self.session.first_draft_ready(&self.draft_id, prompt);
                self.apply(outcome);
                self.send_state();
            }
            Mail::PromptAccepted => {
                self.session.prompt_accepted(&self.draft_id);
                self.send_state();
            }
        }
    }

    fn client(&mut self, subscriber: u64, message: ClientMessage) {
        match message {
            ClientMessage::Hello { .. } => {}
            ClientMessage::Subscribe { draft_id } => {
                if draft_id != self.draft_id {
                    self.error_one(
                        subscriber,
                        format!("{draft_id} is not this session's draft"),
                    );
                }
            }
            ClientMessage::Unsubscribe => {
                self.subscribers.retain(|entry| entry.id != subscriber);
            }
            ClientMessage::Edited {
                since_revision,
                text,
            } => self.edited(subscriber, since_revision, text),
            ClientMessage::Answer { question, choice } => self.answer(question, choice),
            ClientMessage::Send { text, quotes } => self.send(text, quotes),
            ClientMessage::Review { op } => self.review(op),
            ClientMessage::Ping => {
                self.send_one(subscriber, ServerMessage::Pong);
            }
            ClientMessage::Stop => self.unsupported(subscriber, "stopping the agent"),
            ClientMessage::Compact => self.unsupported(subscriber, "compacting the conversation"),
            ClientMessage::SelectionStart { .. } => self.unsupported(subscriber, "selection calls"),
            ClientMessage::SelectionCancel { .. } => {
                self.unsupported(subscriber, "selection calls")
            }
            ClientMessage::SelectionWarm { .. } => self.unsupported(subscriber, "selection calls"),
            ClientMessage::Option { .. } => self.unsupported(subscriber, "selection options"),
            ClientMessage::Ghost { .. } => self.unsupported(subscriber, "ghost completions"),
            ClientMessage::ToggleTask { .. } => self.unsupported(subscriber, "preview checkboxes"),
            ClientMessage::Settings { .. } => self.unsupported(subscriber, "settings"),
        }
    }

    /// The first tab on this draft. The desktop selects the draft when the
    /// window opens, then applies the resulting `loadText`; the server does the
    /// same before sending the state so the socket sees a loaded revision.
    fn select(&mut self) {
        self.autosave = None;
        match self.session.select(&self.draft_id) {
            Ok(outcome) => {
                self.apply(outcome);
                self.send_state();
            }
            Err(err) => {
                self.error(format!("opening the draft failed: {err:#}"));
            }
        }
    }

    fn edited(&mut self, subscriber: u64, since_revision: u64, text: String) {
        if self.session.editor_read_only() {
            self.error_one(subscriber, "the editor is read-only while the agent runs");
            return;
        }
        if !self
            .session
            .is_current(self.session.epoch(), since_revision)
        {
            self.resync(subscriber);
            return;
        }

        let outcome = self.session.edited(text, Instant::now());
        self.apply(outcome);
        self.send_state();
    }

    fn answer(&mut self, question: String, choice: proto::OutsideEditChoice) {
        let Some(held) = self.question.clone() else {
            self.error("there is no open outside-edit question");
            return;
        };
        if held.id() != question {
            self.error("that outside-edit question is no longer open");
            return;
        }

        self.question = None;
        let outcome = self.session.answer(held, proto::choice(choice));
        self.apply(outcome);
        self.send_state();
    }

    fn send(&mut self, text: String, quotes: Vec<String>) {
        let prompt = prompt_with_quotes(&text, &quotes);
        let outcome = self.session.send(prompt, &text);
        self.apply(outcome);
        self.send_state();
    }

    fn review(&mut self, op: proto::ReviewOp) {
        let selected = self.session.review().selected();
        let outcome = match op {
            proto::ReviewOp::Keep => match selected {
                Some(ix) => self.session.keep(ix, false).map(|()| None),
                None => Ok(None),
            },
            proto::ReviewOp::Finish => self.session.finish().map(|()| None),
            proto::ReviewOp::Revert => match selected {
                Some(ix) => self.session.revert(ix).map(Some),
                None => Ok(None),
            },
            proto::ReviewOp::RestoreBefore => self.session.restore_before().map(Some),
        };

        match outcome {
            Ok(Some(outcome)) => {
                self.apply(outcome);
                self.send_state();
            }
            Ok(None) => self.send_state(),
            Err(err) => self.error(format!("the review change failed: {err:#}")),
        }
    }

    fn agent_event(&mut self, event: agent::Event) {
        let running = match &event {
            agent::Event::Ready(_) => None,
            agent::Event::RunStarted => Some(true),
            agent::Event::RunSettled { .. } => Some(false),
            _ => None,
        };
        if let Some(running) = running {
            self.session.agent_running(&self.draft_id, running);
        }

        if matches!(event, agent::Event::Ready(_))
            && let Some(prompt) = self.first_draft_prompt()
        {
            let outcome = self.session.first_draft_ready(&self.draft_id, prompt);
            self.apply(outcome);
        }

        if let Some(mapped) = proto::agent_event(&event) {
            self.broadcast(ServerMessage::Agent { event: mapped });
        }

        if matches!(
            event,
            agent::Event::ToolFinished {
                draft_write: true,
                ..
            }
        ) && let Ok(text) = self.session.drafts().store().read_text(&self.draft_id)
        {
            let (_, outcome) = self.session.agent_wrote(&self.draft_id, &text, Utc::now());
            self.apply(outcome);
        }

        if running.is_some() || matches!(event, agent::Event::Ready(_)) {
            self.send_state();
        }
    }

    fn wake(&mut self, epoch: Epoch, now: Instant) {
        self.autosave = None;
        let outcome = self.session.wake(epoch, now);
        self.apply(outcome);
        self.send_state();
    }

    fn check_outside(&mut self) {
        self.outside_due = Instant::now() + OUTSIDE_POLL;
        let outcome = self.session.check_outside();
        let changed = !outcome.effects.is_empty();
        self.apply(outcome);
        if changed {
            self.send_state();
        }
    }

    /// Mirrors `Chrome::apply`: effects in order, feeding `loadText` and
    /// `replaceText` back as loaded text, and only applying replacement effects
    /// when their epoch and revision are still current.
    fn apply(&mut self, outcome: Outcome) {
        for effect in outcome.effects {
            self.broadcast(ServerMessage::Effect {
                effect: proto::effect(&effect),
            });

            match effect {
                session::Effect::LoadText { epoch, text }
                | session::Effect::ReplaceText { epoch, text } => {
                    let text = normalize_line_endings(&text);
                    self.session.loaded(epoch, &text);
                }
                session::Effect::AskOutsideEdit(question) => self.question = Some(question),
                session::Effect::Prompt { .. } | session::Effect::Offer(_) => {}
                session::Effect::ReplaceRange {
                    epoch,
                    revision,
                    range,
                    text,
                } => {
                    if self.session.is_current(epoch, revision) {
                        let mut next = self.session.text().to_owned();
                        next.replace_range(range, &text);
                        let outcome = self.session.edited(next, Instant::now());
                        self.apply(outcome);
                    }
                }
                session::Effect::ReplaceAll {
                    epoch,
                    revision,
                    text,
                } => {
                    if self.session.is_current(epoch, revision) {
                        let outcome = self.session.edited(text, Instant::now());
                        self.apply(outcome);
                    }
                }
            }
        }

        // `deadline: None` means "leave the timer as it is", exactly as the
        // desktop's apply does after a first-draft prompt or outside-edit ask.
        if let Some(deadline) = outcome.deadline {
            self.autosave = Some((self.session.epoch(), deadline));
        }
        self.session.sync_review();
    }

    fn first_draft_prompt(&self) -> Option<String> {
        let draft = self.session.drafts().current()?;
        let mut prompt = FIRST_DRAFT_PROMPT.to_owned();
        if let Some(note) = draft.meta.note.as_deref().map(str::trim)
            && !note.is_empty()
        {
            prompt.push_str("\n\nWhat to write: ");
            prompt.push_str(note);
        }
        Some(prompt)
    }

    fn snapshot(&mut self) -> Option<proto::Session> {
        let draft = self.session.drafts().current()?.clone();
        let current = self.session.drafts().current_id() == Some(draft.id.as_str());
        let editor_text = if current {
            self.session.text().to_owned()
        } else {
            self.session
                .drafts()
                .store()
                .read_text(&draft.id)
                .unwrap_or_default()
        };
        let meta = proto::meta(&draft, move || editor_text);

        let compared = self.session.sync_review();
        let review = compared.map(|compared| {
            proto::review_of(
                &compared,
                self.session.review().unreviewed(),
                self.session.review().selected(),
            )
        });

        Some(proto::session(
            &self.session,
            &draft.id,
            meta,
            self.session.editor_read_only(),
            review,
        ))
    }

    fn send_state(&mut self) {
        if let Some(snapshot) = self.snapshot() {
            self.broadcast(ServerMessage::Session(Box::new(snapshot)));
        }
    }

    fn resync(&mut self, subscriber: u64) {
        let Some(snapshot) = self.snapshot() else {
            self.error_one(subscriber, "this draft is no longer open");
            return;
        };
        let load = self.load_effect();
        self.send_one(subscriber, ServerMessage::Session(Box::new(snapshot)));
        self.send_one(subscriber, load);
    }

    fn load_effect(&self) -> ServerMessage {
        ServerMessage::Effect {
            effect: proto::effect(&session::Effect::LoadText {
                epoch: self.session.epoch(),
                text: self.session.text().to_owned(),
            }),
        }
    }

    fn broadcast(&mut self, message: ServerMessage) {
        self.subscribers
            .retain(|subscriber| subscriber.sender.send(message.clone()).is_ok());
    }

    fn send_one(&mut self, subscriber: u64, message: ServerMessage) {
        self.subscribers.retain(|entry| {
            if entry.id != subscriber {
                return true;
            }
            entry.sender.send(message.clone()).is_ok()
        });
    }

    fn error(&mut self, message: impl Into<String>) {
        self.broadcast(ServerMessage::Error {
            message: message.into(),
        });
    }

    fn error_one(&mut self, subscriber: u64, message: impl Into<String>) {
        self.send_one(
            subscriber,
            ServerMessage::Error {
                message: message.into(),
            },
        );
    }

    fn unsupported(&mut self, subscriber: u64, feature: &str) {
        self.error_one(subscriber, format!("{feature} are not served yet"));
    }
}

fn prompt_with_quotes(text: &str, quotes: &[String]) -> String {
    let mut prompt = text.to_owned();
    for quote in quotes {
        prompt = format!("<draftmux-selection>\n{quote}\n</draftmux-selection>\n\n{prompt}");
    }
    prompt
}
