import "./main";
import type { ReactElement } from "react";

// The spread can read any prop of the element.
export const SpreadList = ({ item }: { item: ReactElement<object> }) => <b {...item.props} />;
