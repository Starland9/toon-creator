import { type QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { RouterProvider } from "react-router";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import { UiLanguageSync } from "@/features/settings/UiLanguageSync";
import { useEngineEvents } from "@/lib/events";
import { queryClient as appQueryClient } from "@/lib/ipc";
import { getAppRouter } from "@/router";

type AppRouter = ReturnType<typeof getAppRouter>;

interface AppProps {
  /** The router; defaults to the hash router of the app (tests pass a memory router). */
  router?: AppRouter;
  /** The query client; defaults to the one of the app. */
  queryClient?: QueryClient;
}

/** Subscribes to the engine's events for as long as the app lives. Renders nothing. */
function EngineEvents() {
  useEngineEvents();
  return null;
}

export function App({ router = getAppRouter(), queryClient = appQueryClient }: AppProps) {
  return (
    <QueryClientProvider client={queryClient}>
      <TooltipProvider>
        <EngineEvents />
        <UiLanguageSync />
        <RouterProvider router={router} />
        <Toaster />
      </TooltipProvider>
    </QueryClientProvider>
  );
}
