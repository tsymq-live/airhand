import { installTooltips } from "./lib/tooltip";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { store } from "./lib/store";
import "./styles.css";

if (import.meta.env.DEV) Object.assign(window, { __airhand: { store } });

installTooltips(document);
createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
