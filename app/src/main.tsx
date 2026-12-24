import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./app";
import { Daemon } from "./daemon/connection";
import { shell } from "./shell";
import "./styles.css";

const daemon = new Daemon(shell);
void daemon.connect();

const root = document.getElementById("root");
if (!root) {
  throw new Error("The page has no root element.");
}
createRoot(root).render(
  <StrictMode>
    <App daemon={daemon} shell={shell} />
  </StrictMode>,
);
