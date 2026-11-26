import { type QueryClient, useQueryClient } from "@tanstack/react-query";
import {
  commands,
  type EditPatch,
  type Episode,
  type EpisodeDetail,
  type Timeline,
} from "@/bindings";
import { queryKeys, useCommandMutation, useCommandQuery } from "@/lib/ipc";
import { useMediaUrl } from "@/lib/media";
import { episodeKeys } from "./hooks";

/** The query key of the timeline: under the key of the episode, so that its events reload it. */
export function timelineKey(episodeId: string) {
  return [...queryKeys.episode(episodeId), "timeline"] as const;
}

/** The timeline of the episode (`timeline_get`, free): what the screen draws. */
export function useTimeline(seriesId: string, episodeId: string) {
  return useCommandQuery<Timeline>(timelineKey(episodeId), () =>
    commands.timelineGet(seriesId, episodeId),
  );
}

/**
 * The folder of an episode relative to the workspace: the files of its takes, voices and
 * sounds are relative to it. Never changes during a session.
 */
export function useEpisodeFolder(seriesId: string, episodeId: string): string | undefined {
  return useCommandQuery(
    ["episodeFolder", seriesId, episodeId],
    () => commands.episodeFolder(seriesId, episodeId),
    { staleTime: Number.POSITIVE_INFINITY },
  ).data;
}

/** The URL of a file of the episode (a key image, a clip, a sound) for an `<img>` or `<audio>`. */
export function useEpisodeAssetUrl(
  seriesId: string,
  episodeId: string,
  file: string | null | undefined,
): string | undefined {
  const folder = useEpisodeFolder(seriesId, episodeId);
  return useMediaUrl(folder && file ? `${folder}/${file}` : undefined);
}

/** The workspace folder (absolute), to show where a file is and to reveal it in the file manager. */
export function useWorkspacePath(): string | undefined {
  const doctor = useCommandQuery(queryKeys.doctor(), () => commands.doctor(), {
    staleTime: Number.POSITIVE_INFINITY,
  });
  return doctor.data?.workspacePath || undefined;
}

/** Puts an episode the engine has just returned where the screens read it. */
export function storeEpisode(queryClient: QueryClient, episode: Episode): void {
  queryClient.setQueryData<EpisodeDetail>(episodeKeys.detail(episode.id), (detail) =>
    detail ? { ...detail, episode } : detail,
  );
}

/**
 * `edit_update`: the decisions of the user (free). The episode the engine answers with replaces the
 * one on screen, and the timeline is drawn again. The patch is checked as a whole: when something
 * is wrong nothing is written and the error lists every fault.
 */
export function useEditUpdate(seriesId: string, episodeId: string) {
  const queryClient = useQueryClient();
  return useCommandMutation((patch: EditPatch) => commands.editUpdate(seriesId, episodeId, patch), {
    onSuccess: (episode) => storeEpisode(queryClient, episode),
    invalidates: [timelineKey(episodeId)],
  });
}
