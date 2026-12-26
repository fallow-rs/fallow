import { createRoot } from "react-dom/client";
import { App } from "./App";

export { Exported } from "./Exported";

createRoot(document.getElementById("root")!).render(<App />);
