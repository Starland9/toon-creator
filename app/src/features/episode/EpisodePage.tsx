import { ArrowLeft, Loader2, TriangleAlert, X } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useLocation, useParams } from "react-router";
import type { AppError, Episode, ScriptWarning, Series } from "@/bindings";
import { BudgetMeter } from "@/components/BudgetMeter";
import { Button } from "@/components/ui/button";
import { useSeries } from "@/features/series/hooks";
import { errorMessage } from "@/lib/ipc";
import { useEpisode, useEpisodeEstimate } from "./hooks";
import { IdeaView } from "./IdeaView";
import { ScriptEditor } from "./ScriptEditor";
import { ScriptReadOnly } from "./ScriptReadOnly";
import { StageStepper } from "./StageStepper";
import { StoryboardView } from "./StoryboardView";
import { currentStep, isScriptLocked, type StepId } from "./script";
import { ExportStage, MontageStage, VideoStage } from "./stages";

/**
 * `/series/:seriesId/episodes/:episodeId`: one episode, from its idea to its export. The page
 * holds what every step shares (the title, the steps, the budget); the body is the view of the
 * step on screen, which defaults to the step the pipeline is at.
 */
export function EpisodePage() {
  const { t } = useTranslation();
  const { seriesId = "", episodeId = "" } = useParams();
  const series = useSeries(seriesId);
  const detail = useEpisode(seriesId, episodeId);
  const error = detail.error ?? series.error;

  return (
    <div className="mx-auto flex w-full max-w-6xl flex-col gap-6 p-6">
      <Link
        to={`/series/${seriesId}?tab=episodes`}
        className="flex w-fit items-center gap-1.5 text-sm text-muted-foreground hover:text-foreground"
      >
        <ArrowLeft className="size-4" aria-hidden="true" />
        {t("episode.back")}
      </Link>

      {series.data && detail.data ? (
        <EpisodeView
          series={series.data}
          episode={detail.data.episode}
          warnings={detail.data.scriptWarnings}
        />
      ) : (
        <>
          <h1 className="text-2xl font-semibold tracking-tight">{t("pages.episode.title")}</h1>
          {error ? (
            <p role="alert" className="text-sm text-destructive">
              {errorMessage(t, error)}
            </p>
          ) : (
            <p className="flex items-center gap-2 text-sm text-muted-foreground">
              <Loader2 className="size-4 animate-spin" aria-hidden="true" />
              {t("common.loading")}
            </p>
          )}
        </>
      )}
    </div>
  );
}

interface EpisodeViewProps {
  series: Series;
  episode: Episode;
  warnings: ScriptWarning[];
}

function EpisodeView({ series, episode, warnings }: EpisodeViewProps) {
  const { t } = useTranslation();
  const location = useLocation();
  const stage = episode.stage ?? "Idea";
  const estimate = useEpisodeEstimate(series.id, episode.id);
  // What the user picked to look at, for the stage they picked it at: the page follows the
  // pipeline again as soon as the stage changes.
  const [picked, setPicked] = useState<{ stage: string; step: StepId } | null>(null);
  // The step that could not start after a validation, and why (the validation stands).
  const [nextStep, setNextStep] = useState<{
    step: "storyboard" | "video";
    error: AppError;
  } | null>(null);
  const view = picked && picked.stage === stage ? picked.step : currentStep(stage);
  // The error of the script that did not start, sent by the form that created the episode.
  const startError = (location.state as { scriptError?: AppError } | null)?.scriptError ?? null;
  const target = episode.targetDuration;

  return (
    <>
      <header className="flex flex-col gap-1">
        <h1 className="text-2xl font-semibold tracking-tight">{episode.title}</h1>
        <p className="text-sm text-muted-foreground">
          {[
            series.name,
            episode.tone,
            target ? t("episode.idea.durationValue", { min: target.minS, max: target.maxS }) : null,
          ]
            .filter(Boolean)
            .join(" · ")}
        </p>
      </header>

      <StageStepper stage={stage} selected={view} onSelect={(step) => setPicked({ stage, step })} />

      {estimate.data ? (
        <BudgetMeter
          spent={estimate.data.spent}
          reserved={estimate.data.reserved}
          cap={estimate.data.cap}
          className="max-w-md"
        />
      ) : null}

      {nextStep ? (
        <NextStepNotice
          seriesId={series.id}
          step={nextStep.step}
          error={nextStep.error}
          onDismiss={() => setNextStep(null)}
        />
      ) : null}

      <StepBody
        view={view}
        series={series}
        episode={episode}
        warnings={warnings}
        startError={startError}
        onScriptValidated={(validation) =>
          setNextStep(validation.nextStep && { step: "storyboard", error: validation.nextStep })
        }
        onStoryboardValidated={(validation) =>
          setNextStep(validation.nextStep && { step: "video", error: validation.nextStep })
        }
        onOpenStep={(step) => setPicked({ stage, step })}
      />
    </>
  );
}

function StepBody({
  view,
  series,
  episode,
  warnings,
  startError,
  onScriptValidated,
  onStoryboardValidated,
  onOpenStep,
}: {
  view: StepId;
  series: Series;
  episode: Episode;
  warnings: ScriptWarning[];
  startError: AppError | null;
  onScriptValidated: (validation: { nextStep: AppError | null }) => void;
  onStoryboardValidated: (validation: { nextStep: AppError | null }) => void;
  onOpenStep: (step: StepId) => void;
}) {
  const stage = episode.stage ?? "Idea";
  switch (view) {
    case "idea":
      return <IdeaView series={series} episode={episode} startError={startError} />;
    case "script":
      return isScriptLocked(stage) ? (
        <ScriptReadOnly series={series} episode={episode} />
      ) : (
        <ScriptEditor
          series={series}
          episode={episode}
          warnings={warnings}
          onValidated={onScriptValidated}
        />
      );
    case "storyboard":
      return (
        <StoryboardView series={series} episode={episode} onValidated={onStoryboardValidated} />
      );
    case "video":
      return <VideoStage series={series} episode={episode} onOpenStep={onOpenStep} />;
    case "montage":
      return <MontageStage series={series} episode={episode} />;
    case "export":
      return <ExportStage series={series} episode={episode} />;
  }
}

/**
 * A step was validated but the one that follows did not start (FR-014): the storyboard after the
 * script, the video after the storyboard. Says why, and where to fix it. The validation stands.
 */
function NextStepNotice({
  seriesId,
  step,
  error,
  onDismiss,
}: {
  seriesId: string;
  step: "storyboard" | "video";
  error: AppError;
  onDismiss: () => void;
}) {
  const { t } = useTranslation();
  return (
    <div
      role="alert"
      className="flex items-start gap-3 rounded-xl border border-warning/40 bg-warning/10 p-4 text-sm"
    >
      <TriangleAlert className="mt-0.5 size-4 shrink-0 text-warning" aria-hidden="true" />
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <p className="font-medium">
          {t(step === "video" ? "episode.nextStep.videoTitle" : "episode.nextStep.title")}
        </p>
        <p>{errorMessage(t, error)}</p>
        <p className="text-muted-foreground">
          {t(step === "video" ? "episode.nextStep.videoHint" : "episode.nextStep.hint")}
        </p>
        {error.i18nKey === "errors.storyboard.voiceMissing" ? (
          <Link
            to={`/series/${seriesId}?tab=characters`}
            className="w-fit underline underline-offset-4"
          >
            {t("episode.nextStep.chooseVoices")}
          </Link>
        ) : null}
        {error.kind === "ProviderNotConnected" ? (
          <Link to="/settings" className="w-fit underline underline-offset-4">
            {t("episode.scriptJob.openSettings")}
          </Link>
        ) : null}
      </div>
      <Button
        type="button"
        variant="ghost"
        size="icon-sm"
        aria-label={t("common.close")}
        onClick={onDismiss}
      >
        <X aria-hidden="true" />
      </Button>
    </div>
  );
}
