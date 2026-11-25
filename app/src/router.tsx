import { createHashRouter, type RouteObject } from "react-router";
import { AppShell } from "@/components/AppShell";
import { EpisodePage } from "@/features/episode/EpisodePage";
import { SeriesListPage } from "@/features/series/SeriesListPage";
import { SeriesPage } from "@/features/series/SeriesPage";
import { SettingsPage } from "@/features/settings/SettingsPage";
import { SpendingPage } from "@/features/spending/SpendingPage";

/**
 * The routes of the app. Later tasks replace the page components; the paths are the contract of
 * the links between screens.
 */
export const routes: RouteObject[] = [
  {
    path: "/",
    element: <AppShell />,
    children: [
      { index: true, element: <SeriesListPage /> },
      { path: "series/:seriesId", element: <SeriesPage /> },
      { path: "series/:seriesId/episodes/:episodeId", element: <EpisodePage /> },
      { path: "settings", element: <SettingsPage /> },
      { path: "spending", element: <SpendingPage /> },
    ],
  },
];

type AppRouter = ReturnType<typeof createHashRouter>;
let appRouter: AppRouter | undefined;

/**
 * The router of the app, created on first use and then shared. A hash router: the webview serves
 * the app from a custom protocol with no server to answer deep links (`/series/...`), and a
 * reload must stay on the same screen.
 */
export function getAppRouter(): AppRouter {
  appRouter ??= createHashRouter(routes);
  return appRouter;
}
