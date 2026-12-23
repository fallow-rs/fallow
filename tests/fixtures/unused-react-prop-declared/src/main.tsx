import { createRoot } from "react-dom/client";

import { MemoCompared } from "./Comparator";
import { Exported } from "./Exported";
import { ExportedCard, ExportedFirst } from "./ExportedFirst";
import { Parent } from "./Local";
import { ItemReader } from "./ItemReader";
import { ExportedCard as OtherCard, LocalFirst } from "./LocalFirst";
import { Gallery } from "./Picture";
import { Quiet } from "./Quiet";
import { SpreadItems } from "./SpreadItems";
import { Tabs } from "./Tabs";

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
      <Tabs />
      <SpreadItems />
      <Gallery />
      <ItemReader />
      <MemoCompared label="i" onlyCompared={1} />
    </>,
  );
}
