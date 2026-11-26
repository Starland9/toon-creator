import { cn } from "cn";
import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { AppError } from "@/bindings";
import { type Violation, violationsOf } from "@/features/series/violations";
import { errorMessage } from "@/lib/ipc";
import { editViolationMessage } from "./edit";

interface EditErrorProps {
  /** The error of a command, `null` or `undefined` when there is none (nothing is shown). */
  error: AppError | null | undefined;
  /** Violations already shown next to their field: left out here. */
  hide?: (violation: Violation) => boolean;
  className?: string;
}

/**
 * What went wrong with an edit, in the user's words: one line per rule the request broke (the
 * engine lists them all), or the message of the error (a timeline that cannot be built names the
 * shot at fault).
 */
export function EditError({ error, hide, className }: EditErrorProps) {
  const { t } = useTranslation();
  if (!error) return null;
  const all = violationsOf(error);
  const violations = all.filter((violation) => !hide?.(violation));
  if (all.length > 0 && violations.length === 0) return null;

  return (
    <div role="alert" className={cn("flex flex-col gap-1 text-sm text-destructive", className)}>
      {violations.length > 0 ? (
        violations.map((violation) => (
          <p key={`${violation.path}:${violation.code}`} className="flex items-start gap-2">
            <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
            <span>{editViolationMessage(t, violation)}</span>
          </p>
        ))
      ) : (
        <p className="flex items-start gap-2">
          <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
          <span>{errorMessage(t, error)}</span>
        </p>
      )}
    </div>
  );
}
