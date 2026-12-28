import { createRoot } from "react-dom/client";
import type { GrimaudApi } from "../../shared/types";
import { App } from "./App";
import "./styles.css";

declare global {
  interface Window {
    grimaud: GrimaudApi;
  }
}

createRoot(document.getElementById("root")!).render(<App />);
