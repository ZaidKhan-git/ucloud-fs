import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import TrayFlyout from "./TrayFlyout";
import "./index.css";

const isTrayView = new URLSearchParams(window.location.search).get("view") === "tray";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {isTrayView ? <TrayFlyout /> : <App />}
  </React.StrictMode>,
);
