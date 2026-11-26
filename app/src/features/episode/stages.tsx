import { Hourglass } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { Episode, Series } from "@/bindings";
import type { StepId } from "./script";

/** What the view of a step receives. */
export interface StageViewProps {
  series: Series;
  episode: Episode;
}

function ComingSoon({ step }: { step: StepId }) {
  const { t } = useTranslation();
  return (
    <section
      aria-label={t(`episode.steps.${step}`)}
      className="flex flex-col items-start gap-2 rounded-xl border border-dashed p-8"
    >
      <Hourglass className="size-6 text-muted-foreground" aria-hidden="true" />
      <h2 className="text-lg font-semibold tracking-tight">{t(`episode.steps.${step}`)}</h2>
      <p className="text-muted-foreground">{t("episode.soon")}</p>
    </section>
  );
}

// The views of the steps that come after the script. Each one is a placeholder that the task
// which builds the step replaces: `EpisodePage` renders them for the stage the episode is at.

/** Storyboard (voices and key images). Replaced by `StoryboardView` (US4). */
export function StoryboardStage(_props: StageViewProps) {
  return <ComingSoon step="storyboard" />;
}

/** Video and lip-sync. Replaced by the video view (US5). */
export function VideoStage(_props: StageViewProps) {
  return <ComingSoon step="video" />;
}

/** Montage. Replaced by the editing view (US6). */
export function MontageStage(_props: StageViewProps) {
  return <ComingSoon step="montage" />;
}

/** Export. Replaced by the export view (US6). */
export function ExportStage(_props: StageViewProps) {
  return <ComingSoon step="export" />;
}
