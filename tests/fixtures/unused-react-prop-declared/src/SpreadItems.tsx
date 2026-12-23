import { SpreadList } from "./SpreadList";

type ItemProps = { label: string; spreadByParent: boolean };
const Item = ({ label }: ItemProps) => <b>{label}</b>;

export const SpreadItems = () => <SpreadList item={<Item label="a" spreadByParent />} />;
