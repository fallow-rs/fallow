import { memo } from "react";

// A spread, a rest element, an alias or a computed key can read any prop.
const Spread = (props: { label: string; spread: boolean }) => <b {...props} />;
const Rest = ({ label, ...rest }: { label: string; rested: boolean }) => (
  <b {...rest}>{label}</b>
);
const Alias = (props: { label: string; aliased: boolean }) => {
  const all = props;
  return <b>{all.label}</b>;
};
const field = "computed" as "label" | "computed";
const Computed = (props: { label: string; computed: boolean }) => <b>{props[field]}</b>;

// The parameter exists for a shared signature.
const Underscore = (_props: { underscored: boolean }) => <b />;

// The member only guides the caller to one arm of a union.
const Marker = ({ label }: { label: string; paged?: false; onExport?: never }) => <b>{label}</b>;

// Only the comparator reads `compared`.
type ComparedProps = { label: string; compared: string };
const Compared = memo(
  ({ label }: ComparedProps) => <b>{label}</b>,
  (prev, next) => prev.compared === next.compared,
);

// Each component reads a part of the shared type.
type SharedProps = { head: string; tail: string };
const Head = ({ head }: SharedProps) => <b>{head}</b>;
const Tail = (props: SharedProps) => <b>{props.tail}</b>;

// React reads `key` itself.
const Keyed = ({ label }: { key: string; label: string }) => <b>{label}</b>;

export const Quiet = () => (
  <div>
    <Spread label="a" spread />
    <Rest label="a" rested />
    <Alias label="a" aliased />
    <Computed label="a" computed />
    <Underscore underscored />
    <Marker label="a" />
    <Compared label="a" compared="b" />
    <Head head="a" tail="b" />
    <Tail head="a" tail="b" />
    <Keyed key="a" label="b" />
  </div>
);
