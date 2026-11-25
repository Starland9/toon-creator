import { type QueryClient, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { toast } from "sonner";
import { create } from "zustand";
import type {
  AppError,
  BudgetBlocked,
  EpisodeUpdated,
  JobDto,
  RenderDone,
  RenderFailed,
  RenderProgress,
} from "@/bindings";
import i18n from "@/i18n";
import { queryKeys } from "@/lib/ipc";
import { upsertJob } from "@/lib/jobs";
import { formatUsd } from "@/lib/money";

/** The events of the engine, by name (contracts/tauri-commands.md « Événements »). */
export const ENGINE_EVENTS = {
  jobUpdated: "job://updated",
  episodeUpdated: "episode://updated",
  budgetBlocked: "budget://blocked",
  renderProgress: "render://progress",
  renderDone: "render://done",
  renderFailed: "render://failed",
} as const;

/** `true` inside the Tauri webview, `false` in a plain browser, in tests (jsdom) and in Storybook. */
export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

// ------------------------------------------------------------------------------ stores

interface BudgetState {
  /** The last refusal per episode, until the user dismisses it (the dialog of T053 reads it). */
  blockedByEpisode: Record<string, BudgetBlocked>;
  block: (blocked: BudgetBlocked) => void;
  dismiss: (episodeId: string) => void;
  reset: () => void;
}

/** Generations refused by the spending cap (`budget://blocked`). */
export const useBudgetStore = create<BudgetState>()((set) => ({
  blockedByEpisode: {},
  block: (blocked) =>
    set((state) => ({
      blockedByEpisode: { ...state.blockedByEpisode, [blocked.episodeId]: blocked },
    })),
  dismiss: (episodeId) =>
    set((state) => {
      const { [episodeId]: _dismissed, ...rest } = state.blockedByEpisode;
      return { blockedByEpisode: rest };
    }),
  reset: () => set({ blockedByEpisode: {} }),
}));

/** Where a preview or an export render is. */
export interface RenderState {
  renderId: string;
  status: "running" | "done" | "failed";
  /** What it is doing (`encode`, `mix`...). */
  phase: string | null;
  /** From 0 to 1. */
  progress: number;
  /** The video produced, relative to the workspace. */
  outputPath: string | null;
  /** `publication.txt`, for an export. */
  publicationPath: string | null;
  error: AppError | null;
}

interface RenderStoreState {
  renders: Record<string, RenderState>;
  progress: (event: RenderProgress) => void;
  done: (event: RenderDone) => void;
  failed: (event: RenderFailed) => void;
  clear: (renderId: string) => void;
  reset: () => void;
}

/** The renders in progress and the last result of each (`render://*`). */
export const useRenderStore = create<RenderStoreState>()((set) => ({
  renders: {},
  progress: (event) =>
    set((state) => {
      // Events can overtake each other: a late progress must not revive a finished render.
      if (
        state.renders[event.renderId]?.status &&
        state.renders[event.renderId]?.status !== "running"
      ) {
        return state;
      }
      return {
        renders: {
          ...state.renders,
          [event.renderId]: {
            renderId: event.renderId,
            status: "running",
            phase: event.phase,
            progress: event.progress,
            outputPath: null,
            publicationPath: null,
            error: null,
          },
        },
      };
    }),
  done: (event) =>
    set((state) => ({
      renders: {
        ...state.renders,
        [event.renderId]: {
          renderId: event.renderId,
          status: "done",
          phase: state.renders[event.renderId]?.phase ?? null,
          progress: 1,
          outputPath: event.outputPath,
          publicationPath: event.publicationPath,
          error: null,
        },
      },
    })),
  failed: (event) =>
    set((state) => ({
      renders: {
        ...state.renders,
        [event.renderId]: {
          renderId: event.renderId,
          status: "failed",
          phase: state.renders[event.renderId]?.phase ?? null,
          progress: state.renders[event.renderId]?.progress ?? 0,
          outputPath: null,
          publicationPath: null,
          error: event.error,
        },
      },
    })),
  clear: (renderId) =>
    set((state) => {
      const { [renderId]: _cleared, ...rest } = state.renders;
      return { renders: rest };
    }),
  reset: () => set({ renders: {} }),
}));

// ----------------------------------------------------------------------------- handlers

/** `job://updated`: the job joins the jobs cache, and its episode (new take, new cost) reloads. */
export function handleJobUpdated(queryClient: QueryClient, job: JobDto): void {
  queryClient.setQueryData<JobDto[]>(queryKeys.jobs(), (jobs) => upsertJob(jobs, job));
  // Filtered lists (`{ episodeId }`...) cannot be patched without knowing the filter: reload them.
  void queryClient.invalidateQueries({
    queryKey: ["jobs"],
    predicate: (query) => JSON.stringify(query.queryKey) !== JSON.stringify(queryKeys.jobs()),
  });
  void queryClient.invalidateQueries({ queryKey: queryKeys.episode(job.episodeId) });
}

/** `episode://updated`: `episode.json` was written, the screens reload it. */
export function handleEpisodeUpdated(queryClient: QueryClient, event: EpisodeUpdated): void {
  void queryClient.invalidateQueries({ queryKey: queryKeys.episode(event.episodeId) });
  void queryClient.invalidateQueries({ queryKey: queryKeys.seriesDetail(event.seriesId) });
}

/** `budget://blocked`: a generation was refused by the cap; remember it and say so. */
export function handleBudgetBlocked(event: BudgetBlocked): void {
  useBudgetStore.getState().block(event);
  const language = i18n.language;
  toast.warning(
    i18n.t("budget.blockedToast", {
      cap: formatUsd(event.cap, language),
      estimate: formatUsd(event.estimate, language),
      spent: formatUsd(event.spent, language),
      reserved: formatUsd(event.reserved, language),
    }),
  );
}

// ------------------------------------------------------------------------ subscription

type Listen = typeof listen;

/**
 * Subscribes to the engine's events; returns the function that stops listening (also correct
 * when called before `listen` answered: the late subscription is cancelled as soon as it exists).
 * `listenFn` is `listen` of `@tauri-apps/api/event`, replaceable in tests.
 */
export function subscribeEngineEvents(
  queryClient: QueryClient,
  listenFn: Listen = listen,
): () => void {
  let stopped = false;
  const stoppers: Array<() => void> = [];

  const on = <T>(channel: string, handler: (payload: T) => void) => {
    listenFn<T>(channel, (event) => handler(event.payload))
      .then((unlisten) => {
        if (stopped) unlisten();
        else stoppers.push(unlisten);
      })
      .catch((error: unknown) => {
        console.error(`cannot listen to ${channel}`, error);
      });
  };

  on<JobDto>(ENGINE_EVENTS.jobUpdated, (job) => handleJobUpdated(queryClient, job));
  on<EpisodeUpdated>(ENGINE_EVENTS.episodeUpdated, (event) =>
    handleEpisodeUpdated(queryClient, event),
  );
  on<BudgetBlocked>(ENGINE_EVENTS.budgetBlocked, handleBudgetBlocked);
  on<RenderProgress>(ENGINE_EVENTS.renderProgress, (event) =>
    useRenderStore.getState().progress(event),
  );
  on<RenderDone>(ENGINE_EVENTS.renderDone, (event) => useRenderStore.getState().done(event));
  on<RenderFailed>(ENGINE_EVENTS.renderFailed, (event) => useRenderStore.getState().failed(event));

  return () => {
    stopped = true;
    for (const stop of stoppers.splice(0)) stop();
  };
}

/**
 * Keeps the screens in step with the engine: mount it once, near the root. Outside Tauri (tests,
 * a plain browser) there is no engine to listen to and it does nothing.
 */
export function useEngineEvents(): void {
  const queryClient = useQueryClient();
  useEffect(() => {
    if (!isTauri()) return undefined;
    return subscribeEngineEvents(queryClient);
  }, [queryClient]);
}
