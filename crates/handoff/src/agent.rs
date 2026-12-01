//! Building a draft's agent: pi or Claude Code, from the backend its
//! descriptor names. Both frontends construct agents through these functions,
//! so a draft talks to the same process and options wherever it is opened.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use draftmux_agent::{Agent, Events};
use draftmux_claude_rpc::{ClaudeAgent, DraftContext, DraftSession, Record};
use draftmux_pi_rpc::{LaunchSpec, PiAgent};
use draftmux_storage::{Backend, ClaudeSession, Draft, PiSession, Store};
use shell_env::ShellEnv;

/// How long an idle agent process is kept.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// How long pi gets to answer a request. pi answers a prompt only after
/// compacting and running input hooks or an extension command.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// What a Claude draft's agent asks its frontend to keep in the
/// draft's descriptor.
pub type Records = futures::channel::mpsc::UnboundedReceiver<Record>;

/// A Claude draft's process: how long claude gets to answer a control
/// request, and the longest line it may print.
const CLAUDE_CONFIG: draftmux_claude_rpc::Config = draftmux_claude_rpc::Config {
    idle_timeout: IDLE_TIMEOUT,
    request_timeout: REQUEST_TIMEOUT,
    max_record: 16 << 20,
};

/// Keeps `record` in a Claude draft's `backend`.
pub fn record(backend: &mut Backend, record: &Record) {
    let Backend::Claude(claude) = backend else {
        return;
    };
    match record {
        Record::Transcript(path) => claude.transcript = Some(path.clone()),
        Record::Model(model) => claude.model = Some(model.clone()),
        Record::Effort(effort) => claude.effort = effort.clone(),
    }
}

/// The draft's pi agent and the events it reports.
pub fn pi_agent(
    draft: &Draft,
    pi_session: &PiSession,
    env: &Arc<ShellEnv>,
) -> Result<(Arc<dyn Agent>, Events), String> {
    let pi = env.pi().map_err(|err| err.to_string())?.to_path_buf();
    let session_file = pi_session
        .session_file
        .clone()
        .ok_or("This draft has no pi session yet.")?;
    let extension = crate::resources::pi_extension().map_err(|err| format!("{err:#}"))?;
    let env = env.clone();
    let spec = LaunchSpec {
        command: Arc::new(move || env.command(&pi)),
        session_file,
        extension,
        cwd: draft.meta.cwd.clone(),
        agent_dir: pi_session.agent_dir.clone(),
        draft_path: draft.draft_path(),
        instructions: draft.meta.settings.instructions.clone(),
        summary: summary_message(draft),
        context_files: draft.meta.settings.context_files,
    };
    let (agent, events) = PiAgent::new(spec, IDLE_TIMEOUT, REQUEST_TIMEOUT);
    Ok((Arc::new(agent), events))
}

/// The `claude` on the login shell's PATH, once its version is supported.
/// Blocks while it runs claude.
pub fn claude_program(env: &ShellEnv) -> Result<PathBuf, String> {
    let program = env.claude().map_err(|err| err.to_string())?.to_path_buf();
    draftmux_claude_rpc::check_supported(&program, env.vars())?;
    Ok(program)
}

/// `draft`'s Claude Code session, from its descriptor.
pub fn draft_session(draft: &Draft, claude: &ClaudeSession) -> DraftSession {
    DraftSession {
        id: claude.session_id.to_string(),
        dir: draft.session_dir(),
        config_dir: claude.config_dir.clone(),
        fork_boundary: claude.fork.as_ref().map(|fork| fork.boundary.to_string()),
        transcript: claude.transcript.clone(),
    }
}

/// The draft's Claude Code agent, its events and the records it asks to keep.
pub fn claude_agent(
    draft: &Draft,
    claude: &ClaudeSession,
    env: &ShellEnv,
    program: PathBuf,
) -> Result<(Arc<dyn Agent>, Events, Records), String> {
    let spec = draftmux_claude_rpc::LaunchSpec {
        program,
        cwd: draft.meta.cwd.clone(),
        env: env.vars().to_vec(),
        extra_env: Vec::new(),
        model: claude.model.clone(),
        effort: claude.effort.clone(),
        tools: Vec::new(),
        setting_sources: Vec::new(),
        session: Some(draftmux_claude_rpc::Session::Draft(draft_session(
            draft, claude,
        ))),
        hooks: Vec::new(),
        permission_prompt: false,
        system_prompt: None,
    };
    let context = DraftContext {
        draft_path: draft.draft_path(),
        instructions: draft.meta.settings.instructions.clone().unwrap_or_default(),
        target: Box::new(target_syntax(draft)),
        summary: summary_message(draft),
    };
    let (agent, events, records) = ClaudeAgent::new(spec, CLAUDE_CONFIG, context)?;
    Ok((Arc::new(agent), events, records))
}

/// For a draft started from a summary, the message that tells its agent so.
fn summary_message(draft: &Draft) -> Option<String> {
    let summary = draft.meta.summary.as_deref()?;
    let source = draft.meta.source.as_ref()?;
    Some(draftmux_agent::summary_message(summary, &source.path))
}

/// Reads `draft`'s target from its `meta.json`, which the frontends keep
/// current, as the pi extension does; the last one read if that fails.
fn target_syntax(draft: &Draft) -> impl Fn() -> Option<String> + std::marker::Send + Sync + use<> {
    let store = draft.dir.parent().map(Store::new);
    let id = draft.id.clone();
    let last = Mutex::new(draft.meta.target);
    move || {
        let mut last = last.lock().unwrap();
        if let Some(Ok(loaded)) = store.as_ref().map(|store| store.load(&id)) {
            *last = loaded.meta.target;
        }
        Some(draftmux_selection::syntax(*last).to_owned())
    }
}
