//! The scripted golden test for `SessionActor`: open a handed-off draft, let a
//! Pi-shaped agent produce its first draft, then edit and autosave the result.
//!
//! A1.3 replaces the hand-written `draftmux_agent::Event` stream below with a
//! real `fake-pi` process and the server's `AgentActor`. The point of this file
//! is already to pin the WS effect transcript that `SessionActor` produces, so
//! that wiring the process cannot silently change session behavior.

use std::time::Duration;

use draftmux_agent::{Event as AgentEvent, State, Stop, ToolCall, ToolKind, ToolResult};
use draftmux_server::actor::{Hub, Subscriber};
use draftmux_server::proto::{ClientMessage, ServerMessage, Session as WireSession};
use draftmux_storage::{Backend, NewDraft, Source, SourceKind, Store, Target};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const DRAFT_PATH: &str = "/draft.md";
const FIRST_DRAFT: &str = "A thank-you note.\n";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_draft_streamed_edit_and_autosave_match_the_desktop() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let store = Store::new(&root);
    let draft = store
        .create(NewDraft {
            target: Target::Github,
            title: String::new(),
            source: Some(Source {
                kind: SourceKind::Pi,
                path: "/home/u/.pi/sessions/source.jsonl".into(),
            }),
            cwd: "/repo".into(),
            backend: Backend::pi("/home/u/.pi/agent"),
            note: Some("A thank-you note.".into()),
            summary: None,
            settings: Default::default(),
            text: String::new(),
            file: None,
        })
        .unwrap();
    let draft_file = root.join(&draft.id).join("draft.md");

    let hub = Hub::new(store.clone());
    let (out, mut rx) = unbounded_channel();
    hub.subscribe(
        &draft.id,
        Subscriber {
            id: 1,
            sender: out.clone(),
        },
    )
    .unwrap();

    wait_for_message(
        &mut rx,
        &json!({"type": "effect", "effect": {"type": "loadText", "epoch": 1, "text": ""}}),
    )
    .await;
    let session = wait_for_session(&mut rx).await;
    assert_eq!(session.revision, 1);

    hub.agent_event(
        &draft.id,
        AgentEvent::Ready(State {
            model: None,
            thinking: None,
            running: None,
        }),
    )
    .unwrap();
    wait_for_message(
        &mut rx,
        &json!({
            "type": "effect",
            "effect": {
                "type": "prompt",
                "text": "Write the first draft of the message from our conversation.\n\nWhat to write: A thank-you note.",
                "saved": {"ok": ""},
            },
        }),
    )
    .await;
    wait_for_session(&mut rx).await;

    hub.prompt_accepted(&draft.id).unwrap();
    wait_for_session(&mut rx).await;

    hub.agent_event(&draft.id, AgentEvent::RunStarted).unwrap();
    wait_for_message(
        &mut rx,
        &agent_message(json!({"type": "run", "started": true, "aborted": false})),
    )
    .await;
    let running = wait_for_session(&mut rx).await;
    assert!(running.running);

    hub.agent_event(
        &draft.id,
        AgentEvent::ToolStarted(ToolCall {
            id: "edit-1".into(),
            kind: ToolKind::Edit {
                path: DRAFT_PATH.into(),
            },
        }),
    )
    .unwrap();
    wait_for_message(&mut rx, &agent_message(tool_started())).await;

    // fake-pi only replays pi's RPC records; the test performs the file change
    // that the recorded edit tool would have made, then the actor reloads it.
    std::fs::write(&draft_file, FIRST_DRAFT).unwrap();
    hub.agent_event(
        &draft.id,
        AgentEvent::ToolFinished {
            id: "edit-1".into(),
            result: ToolResult {
                output: "done".into(),
                is_error: false,
                duration: Some(Duration::from_millis(12)),
                patch: None,
            },
            draft_write: true,
        },
    )
    .unwrap();

    wait_for_message(&mut rx, &agent_message(tool_finished())).await;
    wait_for_message(
        &mut rx,
        &json!({
            "type": "effect",
            "effect": {"type": "replaceText", "epoch": 1, "text": FIRST_DRAFT},
        }),
    )
    .await;

    hub.agent_event(&draft.id, AgentEvent::AssistantText("Done.".into()))
        .unwrap();
    wait_for_message(
        &mut rx,
        &agent_message(json!({"type": "assistant", "text": "Done.", "ended": false})),
    )
    .await;

    hub.agent_event(
        &draft.id,
        AgentEvent::AssistantEnded {
            text: "Done.".into(),
            stop: Stop::Completed,
        },
    )
    .unwrap();
    wait_for_message(
        &mut rx,
        &agent_message(json!({"type": "assistant", "text": "Done.", "ended": true})),
    )
    .await;

    hub.agent_event(&draft.id, AgentEvent::RunSettled { aborted: false })
        .unwrap();
    wait_for_message(
        &mut rx,
        &agent_message(json!({"type": "run", "started": false, "aborted": false})),
    )
    .await;
    let settled = wait_for_session(&mut rx).await;
    assert!(!settled.running);
    assert_eq!(
        settled.revision, 2,
        "loading the agent's first draft is a revision"
    );

    assert_eq!(std::fs::read_to_string(&draft_file).unwrap(), FIRST_DRAFT);

    // The user's first edit after the agent's write. The actor's autosave timer
    // is real (600 ms in `core::drafts`), so this waits the debounce out.
    hub.forward(
        &draft.id,
        1,
        ClientMessage::Edited {
            since_revision: settled.revision,
            text: format!("{FIRST_DRAFT}\n"),
        },
    )
    .unwrap();
    tokio::time::sleep(Duration::from_millis(750)).await;

    assert_eq!(
        std::fs::read_to_string(&draft_file).unwrap(),
        "A thank-you note.\n\n"
    );
    assert!(!store.load(&draft.id).unwrap().meta.first_draft_pending);
}

async fn wait_for_message(rx: &mut UnboundedReceiver<ServerMessage>, expected: &Value) {
    loop {
        let message = recv(rx).await;
        match recorded(&message) {
            Some(record) if record == *expected => return,
            Some(record) => panic!("expected {expected}, got {record}"),
            None if matches!(message, ServerMessage::Session(_)) => {}
            None => panic!("unexpected message: {message:?}"),
        }
    }
}

async fn wait_for_session(rx: &mut UnboundedReceiver<ServerMessage>) -> WireSession {
    match recv(rx).await {
        ServerMessage::Session(session) => *session,
        message => panic!("expected a session state, got {message:?}"),
    }
}

async fn recv(rx: &mut UnboundedReceiver<ServerMessage>) -> ServerMessage {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("the actor stopped sending")
        .expect("the socket channel closed")
}

fn recorded(message: &ServerMessage) -> Option<Value> {
    match message {
        ServerMessage::Effect { effect } => Some(effect_message(effect)),
        ServerMessage::Agent { event } => Some(agent_message(event)),
        _ => None,
    }
}

fn effect_message(effect: impl serde::Serialize) -> Value {
    json!({"type": "effect", "effect": effect})
}

fn agent_message(event: impl serde::Serialize) -> Value {
    json!({"type": "agent", "event": event})
}

fn tool_started() -> Value {
    json!({
        "type": "toolStarted",
        "id": "edit-1",
        "kind": {"kind": "edit", "path": DRAFT_PATH},
        "status": "running",
        "output": "",
        "patch": null,
        "stats": null,
        "expanded": false,
        "isError": false,
    })
}

fn tool_finished() -> Value {
    json!({
        "type": "toolFinished",
        "id": "edit-1",
        "result": {
            "output": "done",
            "isError": false,
            "millis": 12,
            "patch": null,
            "draftWrite": true,
        },
    })
}
