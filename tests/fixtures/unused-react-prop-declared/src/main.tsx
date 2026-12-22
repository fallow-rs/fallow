import { createRoot } from "react-dom/client";

import { Exported } from "./Exported";
import { Parent } from "./Local";
import { Quiet } from "./Quiet";

const root = document.getElementById("root");
if (root) {
  createRoot(root).render(
    <>
      <Parent />
      <Exported label="f" isLast />
      <Quiet />
    </>,
  );
}
