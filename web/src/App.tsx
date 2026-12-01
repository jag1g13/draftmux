// The shell: a sidebar of drafts, the draft's text, and its preview.
//
// A0.4 lays the frame out and connects to the server. The drafts arrive with
// A1.4, the editor with A2.3 and the preview with A2.5; until then each column
// says what it is waiting for, so a half-built app reads as that rather than as
// an empty one.

import { useEffect, useState } from "react";
import type { DraftSocket, Status } from "./ws/client";
import type { ServerMessage } from "./ws/proto";

export function App({ socket }: { socket: DraftSocket }) {
  const [status, setStatus] = useState<Status>("connecting");
  const [version, setVersion] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    const stopListening = socket.onStatusChange(setStatus);
    const takeMessage = socket.onServerMessage((message: ServerMessage) => {
      if (message.type === "welcome") setVersion(message.version);
      if (message.type === "error") setError(message.message);
    });
    return () => {
      stopListening();
      takeMessage();
    };
  }, [socket]);

  return (
    <div className="shell" data-status={status}>
      <aside className="sidebar">
        <h1>Draftmux</h1>
        <p className="muted">
          {status === "open" ? `connected${version ? ` to ${version}` : ""}` : status}
        </p>
        <p className="muted">No drafts yet.</p>
      </aside>
      <section className="editor">
        <p className="muted">The editor arrives with A2.3.</p>
      </section>
      <section className="preview">
        <p className="muted">The preview arrives with A2.5.</p>
      </section>
      {error && <p role="alert">{error}</p>}
    </div>
  );
}
