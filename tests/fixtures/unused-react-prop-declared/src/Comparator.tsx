import { memo } from "react";

import { Compared } from "./Compared";

export const MemoCompared = memo(Compared, (a, b) => a.onlyCompared === b.onlyCompared);
