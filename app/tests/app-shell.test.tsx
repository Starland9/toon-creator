import { QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router";
import type { AppError, DoctorReport } from "@/bindings";
import { createTestQueryClient, makeError, makeJob } from "./helpers";

const mocks = vi.hoisted(() => ({
  commands: {
    startupError: vi.fn(),
    doctor: vi.fn(),
    mediaBaseUrl: vi.fn(),
  },
}));
vi.mock("@/bindings", () => ({ commands: mocks.commands }));

import { TooltipProvider } from "@/components/ui/tooltip";
import i18n from "@/i18n";
import { queryKeys } from "@/lib/ipc";
import { routes } from "@/router";

const HEALTHY: DoctorReport = {
  ffmpeg: { found: true, version: "6.1.1", hasLibass: true, path: "/usr/bin/ffmpeg", error: null },
  keychain: { available: true, error: null },
  workspacePath: "/home/me/ToonCreator",
  catalogWarnings: 0,
  startupError: null,
};

function renderApp(initialPath = "/") {
  const client = createTestQueryClient();
  const router = createMemoryRouter(routes, { initialEntries: [initialPath] });
  const view = render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <RouterProvider router={router} />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { client, router, ...view };
}

beforeEach(() => {
  mocks.commands.startupError.mockReset().mockResolvedValue(null as AppError | null);
  mocks.commands.doctor.mockReset().mockResolvedValue(HEALTHY);
  mocks.commands.mediaBaseUrl.mockReset().mockResolvedValue("http://127.0.0.1:1/t/");
});

describe("AppShell", () => {
  it("shows the sidebar navigation in French, then in English after a language switch", async () => {
    renderApp();
    const nav = screen.getByRole("navigation", { name: "Navigation principale" });

    expect(within(nav).getByRole("link", { name: "Séries" })).toHaveAttribute("href", "/");
    expect(within(nav).getByRole("link", { name: "Réglages" })).toHaveAttribute(
      "href",
      "/settings",
    );
    expect(within(nav).getByRole("link", { name: "Dépenses" })).toHaveAttribute(
      "href",
      "/spending",
    );
    expect(screen.getByText("Toon Creator")).toBeInTheDocument();

    await act(async () => {
      await i18n.changeLanguage("en");
    });

    const englishNav = screen.getByRole("navigation", { name: "Main navigation" });
    expect(within(englishNav).getByRole("link", { name: "Series" })).toBeInTheDocument();
    expect(within(englishNav).getByRole("link", { name: "Settings" })).toBeInTheDocument();
    expect(within(englishNav).getByRole("link", { name: "Spending" })).toBeInTheDocument();
    expect(within(englishNav).queryByRole("link", { name: "Séries" })).not.toBeInTheDocument();
  });

  it.each([
    ["/", "Séries"],
    ["/series/s1", "Série"],
    ["/series/s1/episodes/e1", "Épisode"],
    ["/settings", "Réglages"],
    ["/spending", "Dépenses"],
  ])("routes %s to a page titled %s", async (path, title) => {
    renderApp(path);

    expect(await screen.findByRole("heading", { level: 1, name: title })).toBeInTheDocument();
  });

  it("marks the current section in the navigation", async () => {
    renderApp("/settings");

    const nav = screen.getByRole("navigation", { name: "Navigation principale" });
    expect(within(nav).getByRole("link", { name: "Réglages" })).toHaveAttribute(
      "aria-current",
      "page",
    );
    expect(within(nav).getByRole("link", { name: "Séries" })).not.toHaveAttribute("aria-current");
  });

  it("navigates with the links", async () => {
    renderApp();

    await userEvent.click(screen.getByRole("link", { name: "Dépenses" }));

    expect(await screen.findByRole("heading", { level: 1, name: "Dépenses" })).toBeInTheDocument();
  });

  it("shows the startup error instead of the screens", async () => {
    mocks.commands.startupError.mockResolvedValue(
      makeError({
        kind: "Conflict",
        i18nKey: "errors.workspaceLocked",
        params: { path: "/home/me/ToonCreator/.lock", pid: 4242 },
      }),
    );

    renderApp("/settings");

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Toon Creator n'a pas pu démarrer");
    expect(alert).toHaveTextContent("4242");
    expect(screen.queryByRole("heading", { level: 1, name: "Réglages" })).not.toBeInTheDocument();
  });

  it("warns when ffmpeg is missing, and explains what to do", async () => {
    mocks.commands.doctor.mockResolvedValue({
      ...HEALTHY,
      ffmpeg: {
        found: false,
        version: null,
        hasLibass: false,
        path: null,
        error: makeError({
          kind: "FfmpegMissing",
          i18nKey: "errors.ffmpegMissing",
          params: { program: "ffmpeg", location: "PATH" },
        }),
      },
    });

    renderApp();

    const banner = await screen.findByRole("status", { name: "Avertissement" });
    expect(banner).toHaveTextContent(/ffmpeg/i);
    expect(banner).toHaveTextContent(/Réglages/);
  });

  it("shows nothing about the health of the machine when all is well", async () => {
    renderApp();

    await waitFor(() => expect(mocks.commands.doctor).toHaveBeenCalled());
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByRole("status", { name: "Avertissement" })).not.toBeInTheDocument();
  });

  it("opens the jobs drawer from the top bar and counts the jobs in progress", async () => {
    const { client } = renderApp();
    client.setQueryData(queryKeys.jobs(), [
      makeJob({ id: "1", state: "running" }),
      makeJob({ id: "2", state: "queued" }),
      makeJob({ id: "3", state: "succeeded" }),
    ]);

    const toggle = await screen.findByRole("button", { name: /Travaux/ });
    await waitFor(() => expect(toggle).toHaveTextContent("2"));
    await userEvent.click(toggle);

    expect(await screen.findByRole("dialog", { name: "Travaux" })).toBeInTheDocument();
  });
});
