import { ArrowLeft, Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link, useParams, useSearchParams } from "react-router";
import type { Series } from "@/bindings";
import { Badge } from "@/components/ui/badge";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { EpisodesTab } from "@/features/episode/EpisodesTab";
import { errorMessage } from "@/lib/ipc";
import { BrandingTab } from "./BrandingTab";
import { CharactersTab } from "./CharactersTab";
import { useSeries } from "./hooks";
import { SeriesMusicTab } from "./SeriesMusicTab";
import { SetsTab } from "./SetsTab";
import { StyleBibleTab } from "./StyleBibleTab";

/**
 * `/series/:seriesId`: one series, in six tabs: style and bible, characters (with their images
 * and voices), sets, the branding of the channel, its background musics (US2), and the episodes
 * (US3). `?tab=` opens
 * another tab than the first (`episodes`, `characters`...): the episode page links back to it.
 */
export function SeriesPage() {
  const { t } = useTranslation();
  const { seriesId = "" } = useParams();
  const series = useSeries(seriesId);

  return (
    <div className="mx-auto flex w-full max-w-6xl flex-col gap-6 p-6">
      <Link
        to="/"
        className="flex w-fit items-center gap-1.5 text-sm text-muted-foreground hover:text-foreground"
      >
        <ArrowLeft className="size-4" aria-hidden="true" />
        {t("series.page.back")}
      </Link>

      {series.data ? (
        <SeriesView series={series.data} />
      ) : (
        <>
          <h1 className="text-2xl font-semibold tracking-tight">{t("pages.seriesDetail.title")}</h1>
          {series.isError ? (
            <p role="alert" className="text-sm text-destructive">
              {errorMessage(t, series.error)}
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

const TABS = ["style", "characters", "sets", "branding", "music", "episodes"] as const;

function SeriesView({ series }: { series: Series }) {
  const { t } = useTranslation();
  const [params] = useSearchParams();
  const requested = params.get("tab");
  const firstTab = TABS.find((tab) => tab === requested) ?? "style";
  const language = series.language ?? "fr-FR";
  return (
    <>
      <header className="flex flex-wrap items-center gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">{series.name}</h1>
        <Badge variant="outline">
          {t(`series.languages.${language}`, { defaultValue: language })}
        </Badge>
      </header>

      <Tabs defaultValue={firstTab}>
        <TabsList>
          <TabsTrigger value="style">{t("series.page.tabs.style")}</TabsTrigger>
          <TabsTrigger value="characters">{t("series.page.tabs.characters")}</TabsTrigger>
          <TabsTrigger value="sets">{t("series.page.tabs.sets")}</TabsTrigger>
          <TabsTrigger value="branding">{t("series.page.tabs.branding")}</TabsTrigger>
          <TabsTrigger value="music">{t("series.page.tabs.music")}</TabsTrigger>
          <TabsTrigger value="episodes">{t("series.page.tabs.episodes")}</TabsTrigger>
        </TabsList>
        <TabsContent value="style" className="pt-4">
          <StyleBibleTab series={series} />
        </TabsContent>
        <TabsContent value="characters" className="pt-4">
          <CharactersTab series={series} />
        </TabsContent>
        <TabsContent value="sets" className="pt-4">
          <SetsTab series={series} />
        </TabsContent>
        <TabsContent value="branding" className="pt-4">
          <BrandingTab series={series} />
        </TabsContent>
        <TabsContent value="music" className="pt-4">
          <SeriesMusicTab series={series} />
        </TabsContent>
        <TabsContent value="episodes" className="pt-4">
          <EpisodesTab series={series} />
        </TabsContent>
      </Tabs>
    </>
  );
}
