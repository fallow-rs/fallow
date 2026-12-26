import { createRoot } from "react-dom/client";

import { Exported } from "./Exported";
import { ExportedCard, ExportedFirst } from "./ExportedFirst";
import { Parent } from "./Local";
import { ExportedCard as OtherCard, LocalFirst } from "./LocalFirst";
import { Quiet } from "./Quiet";

export { ExportedCard } from "./ExportedFirst";
export { ExportedCard as OtherCard } from "./LocalFirst";

const root = document.getElementById("root");
if (root) {
  createRoot(root).render(
    <>
      <Parent />
      <Exported label="f" isLast />
      <ExportedCard label="g" isLast />
      <ExportedFirst />
      <OtherCard label="h" isLast />
      <LocalFirst />
      <Quiet />
    </>,
  );
}
