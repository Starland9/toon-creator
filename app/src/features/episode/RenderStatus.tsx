import { Loader2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import type { RenderState } from "@/lib/events";
import { errorMessage } from "@/lib/ipc";

/** The key of the error of a render that was cancelled by the user. */
const CANCELLED_KEY = "errors.render.cancelled";

interface RenderProgressProps {
  /** The render, as `render://progress` told it; `undefined` right after it was asked for. */
  render: RenderState | undefined;
  /** Stops the render. */
  onCancel: () => void;
  cancelling?: boolean;
}

/** Where a render is: a progress bar with the phase it is in and a button to stop it. */
export function RenderProgress({ render, onCancel, cancelling }: RenderProgressProps) {
  const { t } = useTranslation();
  const percent = Math.round((render?.progress ?? 0) * 100);
  const phase = render?.phase ? t(`episode.edit.render.phases.${render.phase}`, render.phase) : "";
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center justify-between gap-2 text-sm">
        <span role="status" className="flex items-center gap-2 text-muted-foreground">
          <Loader2 className="size-4 shrink-0 animate-spin" aria-hidden="true" />
          {t("episode.edit.render.progress", { phase, percent })}
        </span>
        <Button type="button" variant="outline" size="sm" onClick={onCancel} disabled={cancelling}>
          <X aria-hidden="true" />
          {t("episode.edit.render.cancel")}
        </Button>
      </div>
      <Progress value={percent} aria-label={t("episode.edit.render.progressLabel")} />
    </div>
  );
}

/**
 * Why a render ended without a video. One the user cancelled says so, calmly; anything else is an
 * error (a timeline that cannot be built names the shot at fault).
 */
export function RenderFailure({ render }: { render: RenderState | undefined }) {
  const { t } = useTranslation();
  if (render?.status !== "failed" || !render.error) return null;
  const cancelled = render.error.i18nKey === CANCELLED_KEY;
  return (
    <p
      role={cancelled ? "status" : "alert"}
      className={cancelled ? "text-sm text-muted-foreground" : "text-sm text-destructive"}
    >
      {errorMessage(t, render.error)}
    </p>
  );
}
