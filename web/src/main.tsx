import { render } from "@solidjs/web";
import { App } from "./App";
import "./styles.css";
import "virtual:uno.css";

const root = document.getElementById("root");
if (!root) throw new Error("missing #root");
render(() => <App />, root);
