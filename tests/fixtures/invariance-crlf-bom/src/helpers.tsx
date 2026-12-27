export type UnusedLabel = {
  title: string;
  count: number;
};

export function renderBadge(text: string) {
  return (
    <span className="badge">
      {text}
    </span>
  );
}

export function unusedBadge(text: string) {
  return (
    <div
      data-kind="unused"
    >
      {text}
    </div>
  );
}
