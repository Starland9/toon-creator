import type { Episode, Series } from "@/bindings";
import { EditView } from "./EditView";
import { ExportPanel } from "./ExportPanel";
import type { StepId } from "./script";
import { VideoView } from "./VideoView";

/** What the view of a step receives. */
export interface StageViewProps {
  series: Series;
  episode: Episode;
  /** Goes to another step of the episode (the video view sends the user to the montage). */
  onOpenStep?: (step: StepId) => void;
}

// The views of the steps that come after the storyboard: `EpisodePage` renders them for the
// stage the episode is at.

/** Video and lip-sync: the clip of every shot, then the lip-sync of the shots that speak (US5). */
export function VideoStage({ series, episode, onOpenStep }: StageViewProps) {
  return <VideoView series={series} episode={episode} onOpenStep={onOpenStep} />;
}

/** Montage: the timeline, the preview, the inspector, the music and the export (US6). */
export function MontageStage({ series, episode }: StageViewProps) {
  return <EditView series={series} episode={episode} />;
}

/** Export: the cover and the export itself, once the episode has been exported (US6). */
export function ExportStage({ series, episode }: StageViewProps) {
  return <ExportPanel seriesId={series.id} episode={episode} />;
}
