import { cn } from "cn";
import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import type { AppError } from "@/bindings";
import { violationsOf } from "@/features/series/violations";
import { errorMessage } from "@/lib/ipc";
import { episodeViolationMessage } from "./violations";

interface StoryboardErrorProps {
  /** The error of a command, `null` or `undefined` when there is none (nothing is shown). */
  error: AppError | null | undefined;
  /** The series, to point to where a missing voice is chosen. */
  seriesId: string;
  className?: string;
}

/**
 * What went wrong with a storyboard command, in the user's words: one line per element the
 * engine found missing (« Plan 2 : La voix n'est pas encore faite »), or the message of the
 * error, with the way to fix it when it is somewhere else (the voice of a character, the keys).
 */
export function StoryboardError({ error, seriesId, className }: StoryboardErrorProps) {
  const { t } = useTranslation();
  if (!error) return null;
  const violations = violationsOf(error);

  return (
    <div role="alert" className={cn("flex flex-col gap-1 text-sm text-destructive", className)}>
      {violations.length > 0 ? (
        violations.map((violation) => {
          const shot = /^script\.shots\[(\d+)\]/.exec(violation.path)?.[1];
          return (
            <p key={`${violation.path}:${violation.code}`} className="flex items-start gap-2">
              <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
              <span>
                {shot === undefined
                  ? null
                  : `${t("episode.script.shot", { number: Number(shot) + 1 })} : `}
                {episodeViolationMessage(t, violation)}
              </span>
            </p>
          );
        })
      ) : (
        <p className="flex items-start gap-2">
          <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
          <span>{errorMessage(t, error)}</span>
        </p>
      )}
      {error.i18nKey === "errors.storyboard.voiceMissing" ? (
        <Link
          to={`/series/${seriesId}?tab=characters`}
          className="ml-6 text-foreground underline underline-offset-4"
        >
          {t("episode.nextStep.chooseVoices")}
        </Link>
      ) : null}
      {error.kind === "ProviderNotConnected" ? (
        <Link to="/settings" className="ml-6 text-foreground underline underline-offset-4">
          {t("episode.scriptJob.openSettings")}
        </Link>
      ) : null}
    </div>
  );
}
