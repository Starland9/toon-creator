import { cn } from "cn";
import { Loader2 } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type EpisodeSpend } from "@/bindings";
import { budgetLevel } from "@/components/BudgetMeter";
import { Button } from "@/components/ui/button";
import { NativeSelect } from "@/components/ui/native-select";
import { Progress } from "@/components/ui/progress";
import { errorMessage, queryKeys, useCommandQuery } from "@/lib/ipc";
import { useFormatUsd } from "@/lib/money";
import { DefaultCapEditor } from "./DefaultCapEditor";
import { EpisodeSpending } from "./EpisodeSpending";
import { useFormatPercent } from "./format";
import { ROW_CLASS, SpendTable, Td, Th } from "./parts";

/** `/spending`: what the episodes of a series cost, and the detail of one of them (US7). */
export function SpendingPage() {
  const { t } = useTranslation();
  const selectId = useId();
  const series = useCommandQuery(queryKeys.series(), () => commands.seriesList());
  // The series and the episode the user picked; by default the first series, no episode.
  const [picked, setPicked] = useState<{ seriesId: string; episodeId: string | null } | null>(null);
  const seriesId =
    series.data?.find((candidate) => candidate.id === picked?.seriesId)?.id ?? series.data?.[0]?.id;
  const episodeId = picked && picked.seriesId === seriesId ? picked.episodeId : null;

  return (
    <div className="mx-auto flex w-full max-w-6xl flex-col gap-6 p-6">
      <header className="flex flex-col gap-1">
        <h1 className="text-2xl font-semibold tracking-tight">{t("pages.spending.title")}</h1>
        <p className="text-muted-foreground">{t("spending.intro")}</p>
      </header>

      <DefaultCapEditor />

      {series.isPending ? (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" aria-hidden="true" />
          {t("common.loading")}
        </p>
      ) : series.isError ? (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, series.error)}
        </p>
      ) : seriesId === undefined ? (
        <p className="rounded-xl border border-dashed p-8 text-muted-foreground">
          {t("spending.series.empty")}
        </p>
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-3">
            <label htmlFor={selectId} className="text-sm font-medium">
              {t("spending.series.label")}
            </label>
            <NativeSelect
              id={selectId}
              value={seriesId}
              onChange={(event) => setPicked({ seriesId: event.target.value, episodeId: null })}
            >
              {series.data.map((candidate) => (
                <option key={candidate.id} value={candidate.id}>
                  {candidate.name}
                </option>
              ))}
            </NativeSelect>
          </div>

          <SeriesSpending
            seriesId={seriesId}
            selected={episodeId}
            onSelect={(next) => setPicked({ seriesId, episodeId: next })}
          />
        </>
      )}
    </div>
  );
}

interface SeriesSpendingProps {
  seriesId: string;
  /** The episode whose detail is open. */
  selected: string | null;
  onSelect: (episodeId: string) => void;
}

/** The episodes of a series with what they cost; the selected one shows its detail below. */
function SeriesSpending({ seriesId, selected, onSelect }: SeriesSpendingProps) {
  const { t } = useTranslation();
  const spending = useCommandQuery(queryKeys.ledgerSeries(seriesId), () =>
    commands.ledgerSeries(seriesId),
  );

  if (spending.isPending) {
    return (
      <p className="flex items-center gap-2 text-sm text-muted-foreground">
        <Loader2 className="size-4 animate-spin" aria-hidden="true" />
        {t("common.loading")}
      </p>
    );
  }
  if (spending.isError) {
    return (
      <p role="alert" className="text-sm text-destructive">
        {errorMessage(t, spending.error)}
      </p>
    );
  }
  if (spending.data.length === 0) {
    return (
      <p className="rounded-xl border border-dashed p-8 text-muted-foreground">
        {t("spending.episodes.empty")}
      </p>
    );
  }

  const open = spending.data.find((episode) => episode.episodeId === selected);
  return (
    <>
      <EpisodeTable episodes={spending.data} selected={selected} onSelect={onSelect} />
      {open ? (
        <EpisodeSpending seriesId={seriesId} episodeId={open.episodeId} title={open.title} />
      ) : null}
    </>
  );
}

const LEVEL_BAR: Record<ReturnType<typeof budgetLevel>, string> = {
  ok: "",
  warning: "[&>[data-slot=progress-indicator]]:bg-warning",
  exceeded: "[&>[data-slot=progress-indicator]]:bg-destructive",
};

function EpisodeTable({
  episodes,
  selected,
  onSelect,
}: {
  episodes: readonly EpisodeSpend[];
  selected: string | null;
  onSelect: (episodeId: string) => void;
}) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const formatPercent = useFormatPercent();
  const seriesTotal = episodes.reduce((sum, episode) => sum + episode.total, 0);

  return (
    <section className="flex flex-col gap-2">
      <h2 className="text-lg font-semibold tracking-tight">{t("spending.episodes.title")}</h2>
      <p className="text-sm text-muted-foreground">{t("spending.episodes.hint")}</p>
      <SpendTable label={t("spending.episodes.title")}>
        <thead>
          <tr>
            <Th>{t("spending.episodes.columns.episode")}</Th>
            <Th numeric>{t("spending.episodes.columns.spent")}</Th>
            <Th numeric>{t("spending.episodes.columns.cap")}</Th>
            <Th>{t("spending.episodes.columns.share")}</Th>
          </tr>
        </thead>
        <tbody>
          {episodes.map((episode) => {
            const level = budgetLevel({ spent: episode.total, reserved: 0, cap: episode.cap });
            const ratio = episode.cap > 0 ? episode.total / episode.cap : null;
            const barValue =
              ratio === null ? (episode.total > 0 ? 100 : 0) : Math.min(100, ratio * 100);
            return (
              <tr
                key={episode.episodeId}
                className={cn(ROW_CLASS, selected === episode.episodeId && "bg-muted/50")}
              >
                <Td>
                  <Button
                    type="button"
                    variant="link"
                    className="h-auto p-0"
                    aria-pressed={selected === episode.episodeId}
                    onClick={() => onSelect(episode.episodeId)}
                  >
                    {episode.title}
                  </Button>
                </Td>
                <Td numeric>{formatUsd(episode.total)}</Td>
                <Td numeric>{formatUsd(episode.cap)}</Td>
                <Td className="min-w-48">
                  <div className="flex items-center gap-2">
                    <Progress
                      value={barValue}
                      data-level={level}
                      aria-label={t("budget.meterLabel")}
                      className={cn("h-2 flex-1", LEVEL_BAR[level])}
                    />
                    <span className="w-12 text-right text-xs tabular-nums">
                      {ratio === null ? "—" : formatPercent(ratio)}
                    </span>
                  </div>
                  {level === "ok" ? null : (
                    <p
                      className={cn(
                        "text-xs font-medium",
                        level === "exceeded" ? "text-destructive" : "text-warning",
                      )}
                    >
                      {t(`budget.level.${level}`)}
                    </p>
                  )}
                </Td>
              </tr>
            );
          })}
        </tbody>
        <tfoot>
          <tr className="border-t border-border font-medium">
            <Td>{t("spending.episodes.total")}</Td>
            <Td numeric>{formatUsd(seriesTotal)}</Td>
            <Td />
            <Td />
          </tr>
        </tfoot>
      </SpendTable>
    </section>
  );
}
