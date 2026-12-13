import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { suppressDefaultContextMenu } from "./lib/contextmenu";
import "./styles.css";

// The webview's Back/Reload/Inspect menu stays available while developing only.
if (import.meta.env.PROD) suppressDefaultContextMenu();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
