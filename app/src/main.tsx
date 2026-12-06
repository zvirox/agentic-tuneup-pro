import React from "react";
import ReactDOM from "react-dom/client";
import "@fontsource/inter/400.css";
import "@fontsource/inter/500.css";
import "@fontsource/inter/600.css";
import "@fontsource/inter/700.css";
import App from "./App";
import { startFramePacingProbe } from "./perf";
import "./tailwind.css";

// Counts presented frames (rAF) so scripts/perf-verify.sh can gate the 60 fps
// requirement on a real measurement instead of an external proxy.
void startFramePacingProbe();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>
);
