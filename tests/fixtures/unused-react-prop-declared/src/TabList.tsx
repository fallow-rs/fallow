import { Children, isValidElement, type ReactNode } from "react";

export const TabList = ({ children }: { children: ReactNode }) => (
  <nav>
    {Children.map(children, (child) =>
      isValidElement<{ value: string }>(child) ? <a href={child.props.value}>{child}</a> : null,
    )}
  </nav>
);
