import { TabList } from "./TabList";

// `TabList` reads `value` from the element. Nothing reads `unread`.
type TabProps = { label: string; value: string; unread: boolean };
const Tab = ({ label }: TabProps) => <b>{label}</b>;

export const Tabs = () => (
  <TabList>
    <Tab label="a" value="#a" unread />
  </TabList>
);
