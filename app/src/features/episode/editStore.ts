import { create } from "zustand";

/** A render the screen started: where to follow it, and when (the cache-buster of its file). */
export interface StartedRender {
  renderId: string;
  /** `Date.now()` when it was started. */
  startedAt: number;
}

interface EditUiState {
  /** The last preview render started for each episode (`render://*` tells where it is). */
  previews: Record<string, StartedRender>;
  /** The last export render started for each episode. */
  exports: Record<string, StartedRender>;
  rememberPreview: (episodeId: string, renderId: string) => void;
  rememberExport: (episodeId: string, renderId: string) => void;
  reset: () => void;
}

/**
 * Which render each episode is showing. Leaving the montage for the export step (the stage changes
 * when an export ends) unmounts the view that started it: the id is kept here, the progress and
 * the result are in `useRenderStore`.
 */
export const useEditStore = create<EditUiState>()((set) => ({
  previews: {},
  exports: {},
  rememberPreview: (episodeId, renderId) =>
    set((state) => ({
      previews: { ...state.previews, [episodeId]: { renderId, startedAt: Date.now() } },
    })),
  rememberExport: (episodeId, renderId) =>
    set((state) => ({
      exports: { ...state.exports, [episodeId]: { renderId, startedAt: Date.now() } },
    })),
  reset: () => set({ previews: {}, exports: {} }),
}));
