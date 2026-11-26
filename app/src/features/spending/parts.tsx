import { cn } from "cn";
import { type ReactNode, useId } from "react";

/** A titled block of the spending detail. */
export function Block({
  title,
  children,
  className,
}: {
  title: string;
  children: ReactNode;
  className?: string;
}) {
  const titleId = useId();
  return (
    <section aria-labelledby={titleId} className={cn("flex flex-col gap-2", className)}>
      <h3 id={titleId} className="text-sm font-semibold tracking-tight">
        {title}
      </h3>
      {children}
    </section>
  );
}

/** A table of the spending screens: scrolls sideways on a narrow window instead of squeezing. */
export function SpendTable({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="overflow-x-auto rounded-xl bg-card ring-1 ring-foreground/10">
      <table aria-label={label} className="w-full min-w-max border-collapse text-sm">
        {children}
      </table>
    </div>
  );
}

/** A column header; `numeric` columns are right-aligned like their figures. */
export function Th({ children, numeric = false }: { children: ReactNode; numeric?: boolean }) {
  return (
    <th
      scope="col"
      className={cn(
        "px-3 py-2 text-xs font-medium text-muted-foreground",
        numeric ? "text-right" : "text-left",
      )}
    >
      {children}
    </th>
  );
}

/** A cell; `numeric` cells are right-aligned with figures of equal width. */
export function Td({
  children,
  numeric = false,
  className,
}: {
  children?: ReactNode;
  numeric?: boolean;
  className?: string;
}) {
  return (
    <td className={cn("px-3 py-2", numeric ? "text-right tabular-nums" : "text-left", className)}>
      {children}
    </td>
  );
}

/** The rows of a body get a thin separator. */
export const ROW_CLASS = "border-t border-border first:border-t-0";
