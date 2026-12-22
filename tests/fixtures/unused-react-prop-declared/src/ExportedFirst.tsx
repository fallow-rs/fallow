// The exported component makes `isLast` a part of its public contract. The
// order of the two components does not matter.
type SharedProps = { label: string; isLast: boolean };
export const ExportedCard = ({ label }: SharedProps) => <i>{label}</i>;
const LocalCard = ({ label }: SharedProps) => <b>{label}</b>;

export const ExportedFirst = () => <LocalCard label="a" isLast />;
