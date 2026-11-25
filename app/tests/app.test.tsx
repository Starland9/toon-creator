import { render, screen } from "@testing-library/react";
import { createMemoryRouter } from "react-router";
import { createTestQueryClient } from "./helpers";

const mocks = vi.hoisted(() => ({
  commands: {
    startupError: vi.fn(),
    doctor: vi.fn(),
    mediaBaseUrl: vi.fn(),
  },
}));
vi.mock("@/bindings", () => ({ commands: mocks.commands }));

import { App } from "@/App";
import i18n from "@/i18n";
import fr from "@/i18n/fr.json";
import { routes } from "@/router";

describe("App", () => {
  beforeEach(() => {
    mocks.commands.startupError.mockReset().mockResolvedValue(null);
    mocks.commands.doctor.mockReset().mockResolvedValue({
      ffmpeg: {
        found: true,
        version: "6.1.1",
        hasLibass: true,
        path: "/usr/bin/ffmpeg",
        error: null,
      },
      keychain: { available: true, error: null },
      workspacePath: "/w",
      catalogWarnings: 0,
      startupError: null,
    });
  });

  it("assembles the providers, the router and the toaster", async () => {
    const router = createMemoryRouter(routes, { initialEntries: ["/"] });

    render(<App router={router} queryClient={createTestQueryClient()} />);

    expect(
      await screen.findByRole("heading", { level: 1, name: fr.pages.series.title }),
    ).toBeInTheDocument();
    expect(screen.getByText(fr.app.title)).toBeInTheDocument();
    expect(document.querySelector('section[aria-label^="Notifications"]')).not.toBeNull();
  });

  it("follows the active language (en)", async () => {
    await i18n.changeLanguage("en");
    const router = createMemoryRouter(routes, { initialEntries: ["/settings"] });

    render(<App router={router} queryClient={createTestQueryClient()} />);

    expect(await screen.findByRole("heading", { level: 1, name: "Settings" })).toBeInTheDocument();
  });
});
