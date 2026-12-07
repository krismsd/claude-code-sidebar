import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { Peek } from "./components/Peek";
import { SettingsWindow } from "./components/Settings";
import { StandupWindow } from "./components/StandupWindow";
import { TerminalWindow } from "./components/TerminalWindow";

// The same bundle serves the sidebar, its "peek" window (collapsed-strip hover card) and the
// settings, terminal and standup windows.
const view = new URLSearchParams(window.location.search).get("view");

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {view === "peek" ? (
      <Peek />
    ) : view === "settings" ? (
      <SettingsWindow />
    ) : view === "term" ? (
      <TerminalWindow />
    ) : view === "standup" ? (
      <StandupWindow />
    ) : (
      <App />
    )}
  </React.StrictMode>,
);
