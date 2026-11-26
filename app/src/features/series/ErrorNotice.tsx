import { cn } from "cn";
import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { AppError } from "@/bindings";
import { errorMessage } from "@/lib/ipc";
import { episodesOf, type Violation, violationMessage, violationsOf } from "./violations";

interface ErrorNoticeProps {
  /** The error of a command, `null` or `undefined` when there is none (nothing is shown). */
  error: AppError | null | undefined;
  /** Violations already shown next to their field: left out here. */
  hide?: (violation: Violation) => boolean;
  className?: string;
}

/**
 * What went wrong with a command, in the user's words: one line per rule a request broke, or the
 * message of the error. A conflict that names episodes lists them.
 */
export function ErrorNotice({ error, hide, className }: ErrorNoticeProps) {
  const { t } = useTranslation();
  if (!error) return null;

  const violations = violationsOf(error).filter((violation) => !hide?.(violation));
  const allShownElsewhere = violationsOf(error).length > 0 && violations.length === 0;
  if (allShownElsewhere) return null;

  const episodes = episodesOf(error);
  return (
    <div role="alert" className={cn("flex flex-col gap-1 text-sm text-destructive", className)}>
      {violations.length > 0 ? (
        violations.map((violation) => (
          <p key={`${violation.path}:${violation.code}`} className="flex items-start gap-2">
            <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
            <span>{violationMessage(t, violation)}</span>
          </p>
        ))
      ) : (
        <p className="flex items-start gap-2">
          <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
          <span>{errorMessage(t, error)}</span>
        </p>
      )}
      {episodes.length > 0 ? (
        <ul className="ml-6 list-disc text-foreground">
          {episodes.map((title) => (
            <li key={title}>{title}</li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}
