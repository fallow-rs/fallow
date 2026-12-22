type P1 = { label: string; isLast: boolean };
const Taken = ({ label, isLast }: P1) => <span>{label}</span>;

type P2 = { label: string; isLast: boolean };
const NeverRead = (props: P2) => <span>{props.label}</span>;

type P3 = { label: string; isLast: boolean };
const NeverTaken = ({ label }: P3) => <span>{label}</span>;

const Inline = (props: { label: string; isLast: boolean }) => <span>{props.label}</span>;

export const Parent = () => (
  <div>
    <Taken label="a" isLast />
    <NeverRead label="b" isLast />
    <NeverTaken label="c" isLast />
    <Inline label="d" isLast />
  </div>
);
