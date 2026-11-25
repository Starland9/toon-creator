import { type QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { createTestQueryClient } from "./helpers";

const mocks = vi.hoisted(() => ({
  commands: { mediaBaseUrl: vi.fn() },
}));
vi.mock("@/bindings", () => ({ commands: mocks.commands }));

import { mediaUrl, useMediaBaseUrl, useMediaUrl } from "@/lib/media";

const BASE = "http://127.0.0.1:5123/6f1c/";

describe("mediaUrl", () => {
  it("appends the workspace-relative path to the base", () => {
    expect(mediaUrl(BASE, "series/s1/episodes/e1/ep.mp4")).toBe(
      `${BASE}series/s1/episodes/e1/ep.mp4`,
    );
  });

  it("percent-encodes each segment but keeps the separators", () => {
    expect(mediaUrl(BASE, "series/ma série/épisode 1/clip #2.mp4")).toBe(
      `${BASE}series/ma%20s%C3%A9rie/%C3%A9pisode%201/clip%20%232.mp4`,
    );
    expect(mediaUrl(BASE, "a/what?.png")).toBe(`${BASE}a/what%3F.png`);
    expect(mediaUrl(BASE, "a/100%.png")).toBe(`${BASE}a/100%25.png`);
    expect(mediaUrl(BASE, "a/b&c=d+e.png")).toBe(`${BASE}a/b%26c%3Dd%2Be.png`);
  });

  it("does not need the trailing slash on the base, nor refuse a leading slash on the path", () => {
    expect(mediaUrl("http://127.0.0.1:5123/6f1c", "/a/b.png")).toBe(`${BASE}a/b.png`);
    expect(mediaUrl(BASE, "a//b/./c.png")).toBe(`${BASE}a/b/c.png`);
  });

  it("refuses to climb out of the workspace", () => {
    expect(() => mediaUrl(BASE, "a/../../secret")).toThrow(RangeError);
    expect(() => mediaUrl(BASE, "..")).toThrow(RangeError);
  });

  it("produces a URL the browser resolves to the same path", () => {
    const url = new URL(mediaUrl(BASE, "series/a b/é#.png"));
    expect(url.pathname).toBe("/6f1c/series/a%20b/%C3%A9%23.png");
    expect(url.hash).toBe("");
    expect(url.search).toBe("");
  });
});

let client: QueryClient;

function Wrapper({ children }: { children: ReactNode }) {
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

describe("useMediaBaseUrl", () => {
  beforeEach(() => {
    client = createTestQueryClient();
    mocks.commands.mediaBaseUrl.mockReset();
    mocks.commands.mediaBaseUrl.mockResolvedValue(BASE);
  });

  it("asks the shell once and keeps the answer for the whole session", async () => {
    const wrapper = Wrapper;
    const first = renderHook(() => useMediaBaseUrl(), { wrapper });
    await waitFor(() => expect(first.result.current).toBe(BASE));

    const second = renderHook(() => useMediaBaseUrl(), { wrapper });

    expect(second.result.current).toBe(BASE);
    expect(mocks.commands.mediaBaseUrl).toHaveBeenCalledTimes(1);
  });

  it("is undefined until the base is known, then useMediaUrl builds the URL", async () => {
    const { result } = renderHook(() => useMediaUrl("series/a b.png"), { wrapper: Wrapper });

    expect(result.current).toBeUndefined();
    await waitFor(() => expect(result.current).toBe(`${BASE}series/a%20b.png`));
  });

  it("gives no URL for no path", async () => {
    const { result } = renderHook(() => useMediaUrl(null), { wrapper: Wrapper });

    await waitFor(() => expect(mocks.commands.mediaBaseUrl).toHaveBeenCalled());
    expect(result.current).toBeUndefined();
  });
});
