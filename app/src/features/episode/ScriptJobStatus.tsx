import { Loader2, TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { type AppError, commands, type Episode } from "@/bindings";
import { Button } from "@/components/ui/button";
import { errorMessage, queryKeys, useCommandMutation } from "@/lib/ipc";
import { isActiveJob, jobErrorKey, useJobs } from "@/lib/jobs";
import { useScriptJobs } from "./hooks";

interface ScriptJobStatusProps {
  seriesId: string;
  /** An episode at the stage `Idea`: its script is being written, or is not. */
  episode: Episode;
  /** Why the script did not start when the episode was created, if it did not. */
  startError?: AppError | null;
}

/** An error, and where to fix it when the fix is in the settings. */
function ErrorLine({ error }: { error: AppError }) {
  const { t } = useTranslation();
  return (
    <div role="alert" className="flex flex-col items-start gap-1 text-sm text-destructive">
      <p className="flex items-start gap-2">
        <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
        <span>{errorMessage(t, error)}</span>
      </p>
      {error.kind === "ProviderNotConnected" ? (
        <Link to="/settings" className="ml-6 text-foreground underline underline-offset-4">
          {t("episode.scriptJob.openSettings")}
        </Link>
      ) : null}
    </div>
  );
}

/**
 * Where the script of a new episode is (FR-014: creating the episode launched it): being written,
 * failed (and the way to ask again), or not started (no service connected, spending cap...).
 * It reads the jobs the app has seen (`job://updated`); `script_generate` queues a new one.
 */
export function ScriptJobStatus({ seriesId, episode, startError }: ScriptJobStatusProps) {
  const { t, i18n } = useTranslation();
  const { data: allJobs = [] } = useJobs();
  const scriptJobs = useScriptJobs(episode.id);
  const generate = useCommandMutation(() => commands.scriptGenerate(seriesId, episode.id, null), {
    invalidates: [queryKeys.episode(episode.id)],
  });

  // After "Relancer" the job of that request is the one that counts, until the app sees it.
  const asked = generate.data;
  const job = asked ? allJobs.find((candidate) => candidate.id === asked) : scriptJobs[0];
  const waiting = asked !== undefined && job === undefined;

  if (waiting || (job && (isActiveJob(job) || job.state === "succeeded"))) {
    return (
      <p role="status" className="flex items-center gap-2 text-sm">
        <Loader2 className="size-4 animate-spin text-primary" aria-hidden="true" />
        {t("episode.scriptJob.running")}
      </p>
    );
  }

  if (job?.state === "needs_attention") {
    return (
      <p role="alert" className="flex items-start gap-2 text-sm text-warning">
        <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
        {t("jobs.attentionNotice")} {t("episode.scriptJob.attentionHint")}
      </p>
    );
  }

  const errorKey = job?.state === "failed" ? jobErrorKey(job.errorKind) : null;
  const failure =
    job?.state === "failed"
      ? errorKey && i18n.exists(errorKey)
        ? t(errorKey)
        : (job.errorMessage ?? t("errors.internal"))
      : null;

  return (
    <div className="flex flex-col items-start gap-3">
      {failure ? (
        <p role="alert" className="flex items-start gap-2 text-sm text-destructive">
          <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
          <span>{t("episode.scriptJob.failed", { reason: failure })}</span>
        </p>
      ) : (
        <p className="text-sm text-muted-foreground">{t("episode.scriptJob.none")}</p>
      )}
      {!failure && startError ? <ErrorLine error={startError} /> : null}
      {generate.error ? <ErrorLine error={generate.error} /> : null}
      <Button type="button" onClick={() => generate.mutate()} disabled={generate.isPending}>
        {generate.isPending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
        {failure ? t("episode.scriptJob.retry") : t("episode.scriptJob.generate")}
      </Button>
    </div>
  );
}
