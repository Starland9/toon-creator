import { cn } from "cn";
import { Loader2, TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { Capability } from "@/bindings";
import { errorMessage } from "@/lib/ipc";
import { useFormatUsd } from "@/lib/money";
import { useEpisodeEstimate } from "./hooks";

/** The steps of an episode, in the order they run. */
const CAPABILITY_ORDER: readonly Capability[] = [
  "Text",
  "Voice",
  "Image",
  "Video",
  "LipSync",
  "Music",
  "Sfx",
];

interface EstimatePanelProps {
  seriesId: string;
  episodeId: string;
  className?: string;
}

/**
 * What the rest of the episode will cost, step by step, against the spending cap (FR-013). The
 * engine computes it from the episode on disk (`episode_estimate`), so it is reloaded after every
 * save of the script. Steps that cost nothing are left out. The cap itself is the engine's
 * (constitution III): this only shows whether the estimate fits under it.
 */
export function EstimatePanel({ seriesId, episodeId, className }: EstimatePanelProps) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const estimate = useEpisodeEstimate(seriesId, episodeId);
  const data = estimate.data;

  const rows = data
    ? CAPABILITY_ORDER.map((capability) => ({
        capability,
        cost: data.byCapability[capability] ?? 0,
      })).filter((row) => row.cost > 0)
    : [];
  const projected = data ? data.spent + data.reserved + data.total : 0;
  const overCap = data ? projected > data.cap : false;

  return (
    <section
      aria-label={t("episode.estimate.title")}
      className={cn(
        "flex flex-col gap-3 rounded-xl bg-card p-4 ring-1 ring-foreground/10",
        className,
      )}
    >
      <header className="flex items-center justify-between gap-2">
        <h3 className="text-base font-semibold tracking-tight">{t("episode.estimate.title")}</h3>
        {estimate.isFetching && data ? (
          <Loader2 className="size-4 animate-spin text-muted-foreground" aria-hidden="true" />
        ) : null}
      </header>

      {data ? (
        <>
          {rows.length > 0 ? (
            <ul className="flex flex-col gap-1 text-sm">
              {rows.map(({ capability, cost }) => (
                <li key={capability} className="flex items-baseline justify-between gap-2">
                  <span>{t(`capabilities.${capability}`)}</span>
                  <span className="tabular-nums text-muted-foreground">≈ {formatUsd(cost)}</span>
                </li>
              ))}
            </ul>
          ) : (
            <p className="text-sm text-muted-foreground">{t("episode.estimate.nothing")}</p>
          )}
          <p className="flex items-baseline justify-between gap-2 border-t pt-2 text-sm font-semibold">
            <span>{t("episode.estimate.total")}</span>
            <span className="tabular-nums">≈ {formatUsd(data.total)}</span>
          </p>
          <p className="text-xs text-muted-foreground">
            {t("episode.estimate.projected", {
              projected: formatUsd(projected),
              cap: formatUsd(data.cap),
            })}
          </p>
          {overCap ? (
            <p className="flex items-start gap-1.5 text-xs font-medium text-warning">
              <TriangleAlert className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
              {t("episode.estimate.overCap")}
            </p>
          ) : null}
        </>
      ) : estimate.isError ? (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, estimate.error)}
        </p>
      ) : (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" aria-hidden="true" />
          {t("common.loading")}
        </p>
      )}
    </section>
  );
}
