import { Loader2 } from "lucide-react";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";
import type { AppError, Take } from "@/bindings";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { NativeSelect } from "@/components/ui/native-select";
import { ClipPlayer } from "./ClipPlayer";
import { StoryboardError } from "./StoryboardError";
import type { VideoElementKind } from "./storyboard";
import { TakeCostBadge } from "./TakeCostBadge";

interface CompareTakesDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  seriesId: string;
  /** The position of the shot in the script, from 1. */
  number: number;
  kind: VideoElementKind;
  /** Every take of the element, oldest first. */
  takes: readonly Take[];
  /** The take in use. */
  activeId: string | undefined;
  /** The URL the media server gives a take file (relative to the episode folder). */
  urlOf: (file: string | null | undefined) => string | undefined;
  /** The key image of the shot, shown before a clip plays. */
  poster?: string;
  /** The user chose a take: the screen asks the engine. */
  onSelect: (take: Take) => void;
  selecting: boolean;
  error: AppError | null;
}

function timeOf(take: Take): number {
  const time = Date.parse(take.createdAt);
  return Number.isNaN(time) ? 0 : time;
}

/**
 * Two takes of a clip (or of a lip-sync) side by side (US5 scenario 5): the one in use, and
 * another to watch against it, the most recent by default. FR-019: a regeneration keeps the old
 * takes, so the user can compare and keep the better one; the choice is the engine's `take_select`.
 */
export function CompareTakesDialog({
  open,
  onOpenChange,
  seriesId,
  number,
  kind,
  takes,
  activeId,
  urlOf,
  poster,
  onSelect,
  selecting,
  error,
}: CompareTakesDialogProps) {
  const { t } = useTranslation();
  const [chosen, setChosen] = useState<string | null>(null);

  const active = takes.find((take) => take.id === activeId);
  const others = takes.filter((take) => take.id !== activeId).sort((a, b) => timeOf(b) - timeOf(a));
  const compared = others.find((take) => take.id === chosen) ?? others[0];
  /** « Prise 2 sur 3 »: where a take is among the takes of the element. */
  const positionOf = (take: Take | undefined) =>
    take
      ? t("episode.storyboard.takes.position", {
          index: takes.indexOf(take) + 1,
          count: takes.length,
        })
      : null;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-3xl">
        <DialogHeader>
          <DialogTitle>{t(`episode.video.compare.title.${kind}`, { number })}</DialogTitle>
          <DialogDescription>{t("episode.video.compare.description")}</DialogDescription>
        </DialogHeader>

        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
          <ComparedTake
            heading={t("episode.video.compare.active")}
            label={t("episode.video.compare.activeLabel")}
            take={active}
            position={positionOf(active)}
            urlOf={urlOf}
            poster={poster}
          >
            <Badge variant="secondary">{t("episode.storyboard.takes.active")}</Badge>
          </ComparedTake>
          <ComparedTake
            heading={t("episode.video.compare.other")}
            label={t("episode.video.compare.otherLabel")}
            take={compared}
            position={positionOf(compared)}
            urlOf={urlOf}
            poster={poster}
          >
            {others.length > 1 ? (
              <NativeSelect
                aria-label={t("episode.video.compare.pick")}
                value={compared?.id ?? ""}
                onChange={(event) => setChosen(event.target.value)}
              >
                {others.map((take) => (
                  <option key={take.id} value={take.id}>
                    {positionOf(take)}
                  </option>
                ))}
              </NativeSelect>
            ) : null}
            {compared ? (
              <Button disabled={selecting} onClick={() => onSelect(compared)}>
                {selecting ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
                {t("episode.storyboard.takes.use")}
              </Button>
            ) : null}
          </ComparedTake>
        </div>
        <StoryboardError error={error} seriesId={seriesId} />
      </DialogContent>
    </Dialog>
  );
}

interface ComparedTakeProps {
  heading: string;
  /** The name of the player. */
  label: string;
  take: Take | undefined;
  /** Where the take is among the takes of the element (`Prise 2 sur 3`). */
  position: string | null;
  urlOf: (file: string | null | undefined) => string | undefined;
  poster: string | undefined;
  /** What can be done with the take (its badge, the button that keeps it). */
  children?: ReactNode;
}

/** One side of the comparison: the player of a take, what it cost and the instruction behind it. */
function ComparedTake({
  heading,
  label,
  take,
  position,
  urlOf,
  poster,
  children,
}: ComparedTakeProps) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-2">
      <h3 className="text-sm font-semibold">
        {heading}
        {position ? (
          <span className="ml-2 font-normal text-muted-foreground">{position}</span>
        ) : null}
      </h3>
      <div className="mx-auto w-full max-w-60">
        <ClipPlayer src={take ? urlOf(take.file) : undefined} poster={poster} label={label} />
      </div>
      {take ? (
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <TakeCostBadge take={take} />
          {take.model ? <span className="text-muted-foreground">{take.model.model}</span> : null}
        </div>
      ) : null}
      {take?.promptOverride ? (
        <p className="text-xs text-muted-foreground">
          {t("episode.storyboard.takes.prompt", { prompt: take.promptOverride })}
        </p>
      ) : null}
      <div className="flex flex-wrap items-center gap-2">{children}</div>
    </div>
  );
}
