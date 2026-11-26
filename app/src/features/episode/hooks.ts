import type { JobDto } from "@/bindings";
import {
  commands,
  type EpisodeDetail,
  type EpisodeEstimate,
  type EpisodeSummary,
} from "@/bindings";
import { queryKeys, useCommandQuery } from "@/lib/ipc";
import { useJobs } from "@/lib/jobs";
import { mediaUrl, useMediaBaseUrl } from "@/lib/media";

/**
 * The query keys of the episode screens. They all start with `queryKeys.episode(id)` (or with the
 * key of the series), so that `episode://updated` and `job://updated` reload them with the
 * invalidations `lib/events.ts` already makes.
 */
export const episodeKeys = {
  /** `EpisodeDetail`: the episode and the warnings about its script. */
  detail: (episodeId: string) => queryKeys.episode(episodeId),
  /** `EpisodeEstimate`: what the rest of the episode will cost. */
  estimate: (episodeId: string) => [...queryKeys.episode(episodeId), "estimate"] as const,
  /** `EpisodeSummary[]`: the episodes of a series. */
  list: (seriesId: string) => [...queryKeys.seriesDetail(seriesId), "episodes"] as const,
};

/**
 * An episode and the warnings about its script (`episode_get`). It is the data under
 * `queryKeys.episode(episodeId)`: the screens of the next steps read the episode from here.
 */
export function useEpisode(seriesId: string, episodeId: string) {
  return useCommandQuery<EpisodeDetail>(episodeKeys.detail(episodeId), () =>
    commands.episodeGet(seriesId, episodeId),
  );
}

/** What the rest of the episode will cost, step by step (`episode_estimate`, free). */
export function useEpisodeEstimate(seriesId: string, episodeId: string) {
  return useCommandQuery<EpisodeEstimate>(episodeKeys.estimate(episodeId), () =>
    commands.episodeEstimate(seriesId, episodeId),
  );
}

/** The episodes of a series (`episode_list`). */
export function useEpisodes(seriesId: string) {
  return useCommandQuery<EpisodeSummary[]>(episodeKeys.list(seriesId), () =>
    commands.episodeList(seriesId),
  );
}

/**
 * The jobs that write the script of an episode, the most recent first, from the jobs the app has
 * seen (`job://updated`).
 */
export function useScriptJobs(episodeId: string): JobDto[] {
  const { data: jobs = [] } = useJobs();
  return jobs.filter((job) => job.episodeId === episodeId && job.capability === "Text");
}

const NO_JOBS: JobDto[] = [];

/**
 * Every job of an episode (`jobs_list`), most recently changed first: what the storyboard shows
 * per element. A `job://updated` event reloads it.
 */
export function useEpisodeJobs(episodeId: string): JobDto[] {
  return useJobs({ episodeId }).data ?? NO_JOBS;
}

/**
 * The folder of an episode relative to the workspace (`series/<slug>/episodes/<slug>`): the files
 * of its takes (`takes/<shotId>/keyframe-<id>.png`) are relative to it. Never changes during a
 * session.
 */
export function useEpisodeFolder(seriesId: string, episodeId: string): string | undefined {
  return useCommandQuery(
    ["episodeFolder", episodeId],
    () => commands.episodeFolder(seriesId, episodeId),
    { staleTime: Number.POSITIVE_INFINITY },
  ).data;
}

/**
 * Gives the URL of a file of a take (`takes/<shotId>/voice-<id>.mp3`) for an `<img>` or an
 * `<audio>`; `undefined` until the folder of the episode and the media server are known.
 */
export function useTakeUrl(
  seriesId: string,
  episodeId: string,
): (file: string | null | undefined) => string | undefined {
  const folder = useEpisodeFolder(seriesId, episodeId);
  const base = useMediaBaseUrl();
  return (file) => (base && folder && file ? mediaUrl(base, `${folder}/${file}`) : undefined);
}
