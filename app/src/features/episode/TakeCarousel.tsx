import { ChevronLeft, ChevronRight, Loader2 } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { AppError, Take } from "@/bindings";
import { AudioPlayer } from "@/components/AudioPlayer";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { StoryboardError } from "./StoryboardError";
import type { ElementKind } from "./storyboard";
import { TakeCostBadge } from "./TakeCostBadge";

interface TakeCarouselProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  seriesId: string;
  kind: ElementKind;
  /** The position of the shot in the script, from 1. */
  number: number;
  /** Every take of the element, oldest first. */
  takes: readonly Take[];
  /** The take in use. */
  activeId: string | undefined;
  /** The URL the media server gives a take file (relative to the episode folder). */
  urlOf: (file: string) => string | undefined;
  /** The user chose a take: the screen asks the engine. */
  onSelect: (take: Take) => void;
  selecting: boolean;
  error: AppError | null;
}

/**
 * The takes of one element of a shot, one at a time (FR-019: regenerating keeps the old takes):
 * look at, or listen to, each, and choose the one to keep. The one in use is where it opens.
 */
export function TakeCarousel({
  open,
  onOpenChange,
  seriesId,
  kind,
  number,
  takes,
  activeId,
  urlOf,
  onSelect,
  selecting,
  error,
}: TakeCarouselProps) {
  const { t } = useTranslation();
  const activeIndex = Math.max(
    0,
    takes.findIndex((take) => take.id === activeId),
  );
  const [index, setIndex] = useState(activeIndex);
  const at = Math.min(index, Math.max(0, takes.length - 1));
  const take = takes[at];

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t(`episode.storyboard.takes.title.${kind}`, { number })}</DialogTitle>
          <DialogDescription>{t("episode.storyboard.takes.description")}</DialogDescription>
        </DialogHeader>

        {take ? (
          <div className="flex flex-col gap-3">
            <div className="flex items-center justify-between gap-2">
              <Button
                type="button"
                variant="outline"
                size="icon-sm"
                aria-label={t("episode.storyboard.takes.previous")}
                disabled={at === 0}
                onClick={() => setIndex(at - 1)}
              >
                <ChevronLeft aria-hidden="true" />
              </Button>
              <p className="text-sm font-medium tabular-nums">
                {t("episode.storyboard.takes.position", { index: at + 1, count: takes.length })}
              </p>
              <Button
                type="button"
                variant="outline"
                size="icon-sm"
                aria-label={t("episode.storyboard.takes.next")}
                disabled={at >= takes.length - 1}
                onClick={() => setIndex(at + 1)}
              >
                <ChevronRight aria-hidden="true" />
              </Button>
            </div>

            {kind === "Keyframe" ? (
              <div className="mx-auto aspect-[9/16] max-h-80 overflow-hidden rounded-lg bg-muted">
                {urlOf(take.file) ? (
                  <img
                    src={urlOf(take.file)}
                    alt={t("episode.storyboard.takes.image", { index: at + 1 })}
                    className="size-full object-cover"
                  />
                ) : null}
              </div>
            ) : (
              <AudioPlayer
                src={urlOf(take.file)}
                label={t("episode.storyboard.card.listen")}
                durationS={take.media?.durationS}
              />
            )}

            <div className="flex flex-wrap items-center gap-2 text-xs">
              <TakeCostBadge take={take} />
              {take.model ? (
                <span className="text-muted-foreground">{take.model.model}</span>
              ) : null}
            </div>
            {take.promptOverride ? (
              <p className="text-xs text-muted-foreground">
                {t("episode.storyboard.takes.prompt", { prompt: take.promptOverride })}
              </p>
            ) : null}

            <div className="flex items-center justify-end gap-2">
              {take.id === activeId ? (
                <Badge variant="secondary">{t("episode.storyboard.takes.active")}</Badge>
              ) : (
                <Button disabled={selecting} onClick={() => onSelect(take)}>
                  {selecting ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
                  {t("episode.storyboard.takes.use")}
                </Button>
              )}
            </div>
          </div>
        ) : null}
        <StoryboardError error={error} seriesId={seriesId} />
      </DialogContent>
    </Dialog>
  );
}
