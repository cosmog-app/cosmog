import "@fontsource/ibm-plex-sans/400.css";
import "@fontsource/ibm-plex-sans/500.css";
import "@fontsource/ibm-plex-sans/600.css";
import "@fontsource/ibm-plex-sans/700.css";
import "@fontsource/ibm-plex-mono/400.css";
import "@fontsource/ibm-plex-mono/500.css";
import "@fontsource/ibm-plex-mono/600.css";
import { createSignal } from "solid-js";
import { render } from "solid-js/web";
import { invoke } from "@tauri-apps/api/core";
import App from "./App";
import BootScreen from "./routes/BootScreen";
import Titlebar from "./routes/Titlebar";
import { boot } from "./boot";
import { isDesktopShell } from "./utils/platform";
import { forwardPinch } from "./utils/pinch";
import { blockNativeMenu } from "./utils/nativeMenu";
import "./styles/index.css";

if (import.meta.env.DEV) {
  document.addEventListener("keydown", (e) => {
    if (e.key === "F12" || (e.ctrlKey && e.shiftKey && e.key === "I")) {
      e.preventDefault();
      invoke("open_devtools").catch(() => {});
    }
  });
}

// Only Linux emits it; elsewhere pinch already reaches the page as wheel/gesture events.
if (isDesktopShell) forwardPinch();

// Block native context menu outside text fields (components show their own)
blockNativeMenu();

// Sync render swaps the static splash; boot() advances stage labels.
const root = document.getElementById("root")!;
// Inner panes can flash scrollbars while content settles; hide until booted.
document.body.classList.add("booting");
const [stage, setStage] = createSignal("Loading preferences…");
// Titlebar keeps the undecorated window movable while boot runs.
const disposeBoot = render(() => <><Titlebar bare /><BootScreen stage={stage} /></>, root);
document.getElementById("boot-splash")?.remove();

void boot(setStage).then(({ error }) => {
  disposeBoot();
  render(() => <App bootError={error} />, root);
  requestAnimationFrame(() => document.body.classList.remove("booting"));
});
