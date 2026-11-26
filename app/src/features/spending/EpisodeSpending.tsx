import { cn } from "cn";
import { Loader2 } from "lucide-react";
import { useId } from "react";
import { useTranslation } from "react-i18next";
import {
  type Capability,
  commands,
  type EstimateVsActual,
  type LedgerAmounts,
  type LedgerEntry,
  type LedgerSummary,
} from "@/bindings";
import { errorMessage, queryKeys, useCommandQuery } from "@/lib/ipc";
import { useFormatUsd } from "@/lib/money";
import { formatDateTime, useFormatGapPercent } from "./format";
import { Block, ROW_CLASS, SpendTable, Td, Th } from "./parts";

/** The steps of the pipeline, in the order they run. */
const STEPS: readonly Capability[] = ["Text", "Image", "Video", "Voice", "LipSync", "Music", "Sfx"];

/** How the real costs compare with the estimates: more, less, or the same. */
type Trend = "over" | "under" | "same";

const TREND_COLORS: Record<Trend, string> = {
  over: "text-destructive",
  under: "text-success",
  same: "text-muted-foreground",
};

function trendOf(delta: number): Trend {
  if (delta > 0) return "over";
  if (delta < 0) return "under";
  return "same";
}

interface EpisodeSpendingProps {
  seriesId: string;
  episodeId: string;
  /** The title of the episode, for the heading. */
  title: string;
}

/**
 * What an episode cost (US7, FR-024): the totals, the detail by step and by service, the gap
 * between the estimates and the real costs, and every line of the ledger. The figures are the
 * engine's (`ledger_episode`): nothing is computed here.
 */
export function EpisodeSpending({ seriesId, episodeId, title }: EpisodeSpendingProps) {
  const { t } = useTranslation();
  const titleId = useId();
  const summary = useCommandQuery(queryKeys.ledgerEpisode(episodeId), () =>
    commands.ledgerEpisode(seriesId, episodeId),
  );

  return (
    <section aria-labelledby={titleId} className="flex flex-col gap-5">
      <h2 id={titleId} className="text-lg font-semibold tracking-tight">
        {t("spending.detail.title", { title })}
      </h2>
      {summary.isPending ? (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" aria-hidden="true" />
          {t("common.loading")}
        </p>
      ) : summary.isError ? (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, summary.error)}
        </p>
      ) : (
        <SummaryView summary={summary.data} />
      )}
    </section>
  );
}

function SummaryView({ summary }: { summary: LedgerSummary }) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const hasSpending = summary.entries.length > 0;

  return (
    <>
      <dl className="grid gap-3 sm:grid-cols-2">
        <div
          data-testid="spending-total-spent"
          className="flex flex-col gap-0.5 rounded-xl bg-card p-4 ring-1 ring-foreground/10"
        >
          <dt className="text-xs font-medium text-muted-foreground">
            {t("spending.detail.spent")}
          </dt>
          <dd className="text-2xl font-semibold tabular-nums">
            {formatUsd(summary.totalActualOrEstimated)}
          </dd>
          <dd className="text-xs text-muted-foreground">{t("spending.detail.spentHint")}</dd>
        </div>
        <div
          data-testid="spending-total-estimated"
          className="flex flex-col gap-0.5 rounded-xl bg-card p-4 ring-1 ring-foreground/10"
        >
          <dt className="text-xs font-medium text-muted-foreground">
            {t("spending.detail.estimated")}
          </dt>
          <dd className="text-2xl font-semibold tabular-nums">
            {formatUsd(summary.totalEstimated)}
          </dd>
          <dd className="text-xs text-muted-foreground">{t("spending.detail.estimatedHint")}</dd>
        </div>
      </dl>

      {hasSpending ? (
        <>
          <ByStep amounts={summary.byCapability} />
          <ByProvider amounts={summary.byProvider} />
          <Gap summary={summary} />
          <Entries entries={summary.entries} />
        </>
      ) : (
        <p className="text-sm text-muted-foreground">{t("spending.detail.empty")}</p>
      )}
    </>
  );
}

// -------------------------------------------------------------------------------------- groups

function ByStep({ amounts }: { amounts: LedgerSummary["byCapability"] }) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const title = t("spending.detail.byStep.title");
  const rows = STEPS.flatMap((step) => {
    const found = amounts[step];
    return found ? [{ step, ...found }] : [];
  });

  return (
    <Block title={title}>
      <SpendTable label={title}>
        <thead>
          <tr>
            <Th>{t("spending.detail.byStep.step")}</Th>
            <Th numeric>{t("spending.detail.count")}</Th>
            <Th numeric>{t("spending.detail.estimated")}</Th>
            <Th numeric>{t("spending.detail.spent")}</Th>
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={row.step} className={ROW_CLASS}>
              <Td>{t(`capabilities.${row.step}`)}</Td>
              <Td numeric>{row.count}</Td>
              <Td numeric>{formatUsd(row.estimated)}</Td>
              <Td numeric>{formatUsd(row.actualOrEstimated)}</Td>
            </tr>
          ))}
        </tbody>
      </SpendTable>
    </Block>
  );
}

function ByProvider({ amounts }: { amounts: Record<string, LedgerAmounts> }) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const providerName = useProviderName();
  const title = t("spending.detail.byProvider.title");

  return (
    <Block title={title}>
      <SpendTable label={title}>
        <thead>
          <tr>
            <Th>{t("spending.detail.byProvider.provider")}</Th>
            <Th numeric>{t("spending.detail.count")}</Th>
            <Th numeric>{t("spending.detail.estimated")}</Th>
            <Th numeric>{t("spending.detail.spent")}</Th>
          </tr>
        </thead>
        <tbody>
          {Object.entries(amounts).map(([provider, row]) => (
            <tr key={provider} className={ROW_CLASS}>
              <Td>{providerName(provider)}</Td>
              <Td numeric>{row.count}</Td>
              <Td numeric>{formatUsd(row.estimated)}</Td>
              <Td numeric>{formatUsd(row.actualOrEstimated)}</Td>
            </tr>
          ))}
        </tbody>
      </SpendTable>
    </Block>
  );
}

/** The display name of a service (as the settings name it); its id while the list loads. */
function useProviderName(): (id: string) => string {
  const providers = useCommandQuery(queryKeys.providers(), () => commands.providersList());
  return (id) => providers.data?.find((provider) => provider.id === id)?.displayName ?? id;
}

// ------------------------------------------------------------------------------------- gap

/** The estimates against the real costs, over the rows that have a real cost (SC-004). */
function Gap({ summary }: { summary: LedgerSummary }) {
  const { t } = useTranslation();
  const title = t("spending.detail.gap.title");
  // Without any real cost there is nothing to compare: the totals above are all estimates.
  const hasActual = summary.entries.some((entry) => entry.actual !== null);

  return (
    <Block title={title}>
      {hasActual ? (
        <GapFigures gap={summary.estimateVsActual} />
      ) : (
        <p className="text-sm text-muted-foreground">{t("spending.detail.gap.none")}</p>
      )}
    </Block>
  );
}

function GapFigures({ gap }: { gap: EstimateVsActual }) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const formatPercent = useFormatGapPercent();
  const trend = trendOf(gap.delta);

  return (
    <div className="flex flex-col gap-2">
      <dl className="grid gap-3 sm:grid-cols-3">
        <div className="flex flex-col gap-0.5 rounded-xl bg-card p-4 ring-1 ring-foreground/10">
          <dt className="text-xs font-medium text-muted-foreground">
            {t("spending.detail.gap.estimated")}
          </dt>
          <dd className="text-lg font-semibold tabular-nums">
            {formatUsd(gap.estimatedTotalForEntriesWithActual)}
          </dd>
        </div>
        <div className="flex flex-col gap-0.5 rounded-xl bg-card p-4 ring-1 ring-foreground/10">
          <dt className="text-xs font-medium text-muted-foreground">
            {t("spending.detail.gap.actual")}
          </dt>
          <dd className="text-lg font-semibold tabular-nums">{formatUsd(gap.actualTotal)}</dd>
        </div>
        <div
          data-testid="spending-gap"
          data-trend={trend}
          className="flex flex-col gap-0.5 rounded-xl bg-card p-4 ring-1 ring-foreground/10"
        >
          <dt className="text-xs font-medium text-muted-foreground">
            {t("spending.detail.gap.delta")}
          </dt>
          <dd className={cn("text-lg font-semibold tabular-nums", TREND_COLORS[trend])}>
            {gap.delta > 0 ? "+" : ""}
            {formatUsd(gap.delta)}{" "}
            <span className="text-sm font-medium">
              {gap.deltaPct === null ? "—" : formatPercent(gap.deltaPct)}
            </span>
          </dd>
          <dd className={cn("text-xs", TREND_COLORS[trend])}>
            {t(`spending.detail.gap.trend.${trend}`)}
          </dd>
        </div>
      </dl>
      <p className="text-xs text-muted-foreground">{t("spending.detail.gap.explain")}</p>
    </div>
  );
}

// ---------------------------------------------------------------------------------- entries

function Entries({ entries }: { entries: readonly LedgerEntry[] }) {
  const { t, i18n } = useTranslation();
  const formatUsd = useFormatUsd();
  const providerName = useProviderName();
  const title = t("spending.detail.entries.title");

  return (
    <Block title={title}>
      <SpendTable label={title}>
        <thead>
          <tr>
            <Th>{t("spending.detail.entries.date")}</Th>
            <Th>{t("spending.detail.byStep.step")}</Th>
            <Th>{t("spending.detail.byProvider.provider")}</Th>
            <Th>{t("spending.detail.entries.model")}</Th>
            <Th numeric>{t("spending.detail.estimated")}</Th>
            <Th numeric>{t("spending.detail.entries.actual")}</Th>
          </tr>
        </thead>
        <tbody>
          {entries.map((entry) => (
            <tr key={entry.id} className={ROW_CLASS}>
              <Td className="whitespace-nowrap">
                {formatDateTime(entry.createdAt, i18n.language)}
              </Td>
              <Td>{t(`capabilities.${entry.capability}`)}</Td>
              <Td>{providerName(entry.provider)}</Td>
              <Td className="font-mono text-xs">{entry.model}</Td>
              <Td numeric>{formatUsd(entry.estimated)}</Td>
              <Td numeric className={entry.actual === null ? "text-muted-foreground" : undefined}>
                {entry.actual === null
                  ? t("spending.detail.entries.actualUnknown")
                  : formatUsd(entry.actual)}
              </Td>
            </tr>
          ))}
        </tbody>
      </SpendTable>
    </Block>
  );
}
