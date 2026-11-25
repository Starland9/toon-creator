import { QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { toast } from "sonner";
import type {
  BudgetBlocked,
  EpisodeUpdated,
  RenderDone,
  RenderFailed,
  RenderProgress,
} from "@/bindings";
import { queryKeys } from "@/lib/ipc";
import { createTestQueryClient, makeError, makeJob } from "./helpers";

type Handler = (event: { payload: unknown }) => void;

const mocks = vi.hoisted(() => ({
  listen: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("@/bindings", () => ({ commands: {} }));

import { isTauri, useBudgetStore, useEngineEvents, useRenderStore } from "@/lib/events";

const CHANNELS = [
  "job://updated",
  "episode://updated",
  "budget://blocked",
  "render://progress",
  "render://done",
  "render://failed",
];

type TauriWindow = Window & { __TAURI_INTERNALS__?: unknown };

function setTauri(present: boolean) {
  if (present) {
    (window as TauriWindow).__TAURI_INTERNALS__ = {};
  } else {
    delete (window as TauriWindow).__TAURI_INTERNALS__;
  }
}

/** Fake `listen`: records the handlers by channel and hands out one `unlisten` per call. */
function installFakeListen() {
  const handlers = new Map<string, Handler>();
  const unlisteners = new Map<string, ReturnType<typeof vi.fn>>();
  mocks.listen.mockImplementation(async (channel: string, handler: Handler) => {
    handlers.set(channel, handler);
    const unlisten = vi.fn();
    unlisteners.set(channel, unlisten);
    return unlisten;
  });
  return {
    handlers,
    unlisteners,
    emit: (channel: string, payload: unknown) => {
      const handler = handlers.get(channel);
      if (!handler) throw new Error(`nobody listens to ${channel}`);
      handler({ payload });
    },
  };
}

function setup() {
  const client = createTestQueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return { client, wrapper };
}

beforeEach(() => {
  mocks.listen.mockReset();
  useBudgetStore.getState().reset();
  useRenderStore.getState().reset();
});

afterEach(() => {
  setTauri(false);
  vi.restoreAllMocks();
});

describe("isTauri", () => {
  it("is false in a plain browser or jsdom and true once the Tauri bridge is injected", () => {
    expect(isTauri()).toBe(false);
    setTauri(true);
    expect(isTauri()).toBe(true);
  });
});

describe("useEngineEvents outside Tauri", () => {
  it("is a no-op: it never subscribes", () => {
    const { wrapper } = setup();

    const { unmount } = renderHook(() => useEngineEvents(), { wrapper });
    unmount();

    expect(mocks.listen).not.toHaveBeenCalled();
  });
});

describe("useEngineEvents inside Tauri", () => {
  it("listens to every channel of the contract and stops on unmount", async () => {
    setTauri(true);
    const fake = installFakeListen();
    const { wrapper } = setup();

    const { unmount } = renderHook(() => useEngineEvents(), { wrapper });
    await waitFor(() => expect(fake.handlers.size).toBe(CHANNELS.length));
    expect([...fake.handlers.keys()].sort()).toEqual([...CHANNELS].sort());

    unmount();

    await waitFor(() => {
      for (const unlisten of fake.unlisteners.values()) expect(unlisten).toHaveBeenCalledTimes(1);
    });
  });

  it("does not leak a listener when it unmounts before `listen` answers", async () => {
    setTauri(true);
    const unlisten = vi.fn();
    let resolveListen: (value: () => void) => void = () => undefined;
    mocks.listen.mockImplementation(
      () =>
        new Promise<() => void>((resolve) => {
          resolveListen = resolve;
        }),
    );
    const { wrapper } = setup();

    const { unmount } = renderHook(() => useEngineEvents(), { wrapper });
    unmount();
    resolveListen(unlisten);

    await waitFor(() => expect(unlisten).toHaveBeenCalled());
  });

  it("job://updated puts the job in the jobs cache (newest state wins) and reloads its episode", async () => {
    setTauri(true);
    const fake = installFakeListen();
    const { client, wrapper } = setup();
    const invalidate = vi.spyOn(client, "invalidateQueries");
    renderHook(() => useEngineEvents(), { wrapper });
    await waitFor(() => expect(fake.handlers.size).toBe(CHANNELS.length));

    const job = makeJob({ state: "queued" });
    fake.emit("job://updated", job);
    fake.emit("job://updated", { ...job, state: "running", updatedAt: "2026-11-26T10:01:00Z" });
    const other = makeJob({ id: "0193b2c4-0000-7000-8000-0000000000a2", state: "failed" });
    fake.emit("job://updated", other);

    const cached = client.getQueryData<unknown[]>(queryKeys.jobs());
    expect(cached).toHaveLength(2);
    expect(cached).toContainEqual(expect.objectContaining({ id: job.id, state: "running" }));
    expect(cached).toContainEqual(expect.objectContaining({ id: other.id, state: "failed" }));
    expect(invalidate).toHaveBeenCalledWith({ queryKey: queryKeys.episode(job.episodeId) });
  });

  it("episode://updated reloads the episode (and its series)", async () => {
    setTauri(true);
    const fake = installFakeListen();
    const { client, wrapper } = setup();
    const invalidate = vi.spyOn(client, "invalidateQueries");
    renderHook(() => useEngineEvents(), { wrapper });
    await waitFor(() => expect(fake.handlers.size).toBe(CHANNELS.length));

    const payload: EpisodeUpdated = { seriesId: "series-1", episodeId: "episode-1" };
    fake.emit("episode://updated", payload);

    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["episode", "episode-1"] });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["series", "series-1"] });
  });

  it("budget://blocked is kept in the store and announced by a toast", async () => {
    setTauri(true);
    const fake = installFakeListen();
    const warning = vi.spyOn(toast, "warning").mockImplementation(() => "toast-id");
    const { wrapper } = setup();
    renderHook(() => useEngineEvents(), { wrapper });
    await waitFor(() => expect(fake.handlers.size).toBe(CHANNELS.length));

    const payload: BudgetBlocked = {
      episodeId: "episode-1",
      cap: 25_000_000,
      spent: 24_000_000,
      reserved: 500_000,
      estimate: 2_000_000,
    };
    fake.emit("budget://blocked", payload);

    expect(useBudgetStore.getState().blockedByEpisode["episode-1"]).toEqual(payload);
    expect(warning).toHaveBeenCalledTimes(1);
    expect(String(warning.mock.calls[0]?.[0])).toContain("25");

    useBudgetStore.getState().dismiss("episode-1");
    expect(useBudgetStore.getState().blockedByEpisode["episode-1"]).toBeUndefined();
  });

  it("render://* feeds the render store", async () => {
    setTauri(true);
    const fake = installFakeListen();
    const { wrapper } = setup();
    renderHook(() => useEngineEvents(), { wrapper });
    await waitFor(() => expect(fake.handlers.size).toBe(CHANNELS.length));

    const progress: RenderProgress = { renderId: "r1", phase: "encode", progress: 0.4 };
    fake.emit("render://progress", progress);
    expect(useRenderStore.getState().renders.r1).toMatchObject({
      status: "running",
      phase: "encode",
      progress: 0.4,
    });

    const done: RenderDone = { renderId: "r1", outputPath: "a/final.mp4", publicationPath: null };
    fake.emit("render://done", done);
    expect(useRenderStore.getState().renders.r1).toMatchObject({
      status: "done",
      progress: 1,
      outputPath: "a/final.mp4",
    });

    const error = makeError({ kind: "FfmpegMissing", i18nKey: "errors.ffmpegMissing" });
    const failed: RenderFailed = { renderId: "r2", error };
    fake.emit("render://failed", failed);
    expect(useRenderStore.getState().renders.r2).toMatchObject({ status: "failed", error });

    useRenderStore.getState().clear("r1");
    expect(useRenderStore.getState().renders.r1).toBeUndefined();
  });

  it("a late progress event does not bring a finished render back to life", async () => {
    setTauri(true);
    const fake = installFakeListen();
    const { wrapper } = setup();
    renderHook(() => useEngineEvents(), { wrapper });
    await waitFor(() => expect(fake.handlers.size).toBe(CHANNELS.length));

    fake.emit("render://done", {
      renderId: "r1",
      outputPath: "a/final.mp4",
      publicationPath: null,
    });
    fake.emit("render://progress", { renderId: "r1", phase: "encode", progress: 0.9 });

    expect(useRenderStore.getState().renders.r1?.status).toBe("done");
  });
});
