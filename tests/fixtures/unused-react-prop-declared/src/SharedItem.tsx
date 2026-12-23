const Item = ({ label }: { label: string; spreadByImporter: string }) => <b>{label}</b>;

export const item = <Item label="a" spreadByImporter="b" />;
