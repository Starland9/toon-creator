import { type QueryClient, useQueryClient } from "@tanstack/react-query";
import { commands, type Series } from "@/bindings";
import { queryKeys, useCommandMutation, useCommandQuery } from "@/lib/ipc";
import { useMediaUrl } from "@/lib/media";

/** The series being edited. */
export function useSeries(seriesId: string) {
  return useCommandQuery(queryKeys.seriesDetail(seriesId), () => commands.seriesGet(seriesId));
}

/** Keeps what the screens read in line with a series the engine has just returned. */
export function storeSeries(queryClient: QueryClient, series: Series) {
  queryClient.setQueryData(queryKeys.seriesDetail(series.id), series);
  // The list shows the name and the date of the last change: only that query, not the details.
  void queryClient.invalidateQueries({ queryKey: queryKeys.series(), exact: true });
}

/**
 * A command that changes a series and returns it (every command of this screen does): the
 * returned series replaces the one on screen, and the list of series is reloaded.
 */
export function useSeriesMutation<TVariables = void>(
  command: (variables: TVariables) => Promise<Series>,
) {
  const queryClient = useQueryClient();
  return useCommandMutation(command, {
    onSuccess: (series) => storeSeries(queryClient, series),
  });
}

/**
 * The folder of a series relative to the workspace (`series/<slug>-<id8>`): the assets of a series
 * (`characters/<id>/ref-01.png`) are relative to it, and it cannot be told from the name of the
 * series (a folder is never renamed). Never changes during a session.
 */
export function useSeriesFolder(seriesId: string): string | undefined {
  return useCommandQuery(["seriesFolder", seriesId], () => commands.seriesFolder(seriesId), {
    staleTime: Number.POSITIVE_INFINITY,
  }).data;
}

/** The URL of an asset of a series for an `<img>` or an `<audio>`, `undefined` until it is known. */
export function useSeriesAssetUrl(
  seriesId: string,
  asset: string | null | undefined,
): string | undefined {
  const folder = useSeriesFolder(seriesId);
  return useMediaUrl(folder && asset ? `${folder}/${asset}` : undefined);
}
