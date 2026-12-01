// Starts the page: the token from the URL fragment, the socket, the shell.

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App } from "./App";
import { DraftSocket, browserSocket } from "./ws/client";
import { tokenFromFragment } from "./ws/proto";

const socket = new DraftSocket(
  {
    open: browserSocket(),
    every: (milliseconds, run) => {
      const id = window.setInterval(run, milliseconds);
      return () => window.clearInterval(id);
    },
    after: (milliseconds, run) => {
      const id = window.setTimeout(run, milliseconds);
      return () => window.clearTimeout(id);
    },
  },
  tokenFromFragment(window.location.hash),
);
socket.start();

const root = document.getElementById("root");
if (!root) throw new Error("the page has no #root to render into");

createRoot(root).render(
  <StrictMode>
    <App socket={socket} />
  </StrictMode>,
);
