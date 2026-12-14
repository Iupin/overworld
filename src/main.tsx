import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { suppressDefaultContextMenu } from "./lib/contextmenu";
import { preventThumbButtonNavigation } from "./lib/mouseNavigation";
import "./styles.css";

// The webview's Back/Reload/Inspect menu stays available while developing only.
if (import.meta.env.PROD) suppressDefaultContextMenu();
// The mouse's thumb buttons never navigate the webview (one may be the save hotkey).
preventThumbButtonNavigation();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
