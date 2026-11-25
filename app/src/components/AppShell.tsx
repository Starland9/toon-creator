import { cn } from "cn";
import {
  Clapperboard,
  Library,
  ListChecks,
  Loader2,
  type LucideIcon,
  Settings,
  TriangleAlert,
  Wallet,
} from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, Outlet, useLocation } from "react-router";
import { type AppError, commands, type DoctorReport } from "@/bindings";
import { JobsDrawer } from "@/components/JobsDrawer";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { errorMessage, queryKeys, useCommandQuery } from "@/lib/ipc";
import { useActiveJobCount } from "@/lib/jobs";

interface NavItem {
  to: string;
  labelKey: string;
  icon: LucideIcon;
  /** Whether `pathname` belongs to this section (a series page belongs to « Séries »). */
  owns: (pathname: string) => boolean;
}

const NAV_ITEMS: readonly NavItem[] = [
  {
    to: "/",
    labelKey: "nav.series",
    icon: Library,
    owns: (pathname) => pathname === "/" || pathname.startsWith("/series"),
  },
  {
    to: "/settings",
    labelKey: "nav.settings",
    icon: Settings,
    owns: (pathname) => pathname.startsWith("/settings"),
  },
  {
    to: "/spending",
    labelKey: "nav.spending",
    icon: Wallet,
    owns: (pathname) => pathname.startsWith("/spending"),
  },
];

/**
 * The frame of every screen: sidebar (series, settings, spending), top bar with the jobs drawer
 * toggle, a warning when the machine lacks something (ffmpeg, keychain), and the screen itself.
 * When the application could not start at all, it shows why instead of its screens.
 */
export function AppShell() {
  const startup = useCommandQuery(queryKeys.startupError(), () => commands.startupError(), {
    staleTime: Number.POSITIVE_INFINITY,
  });

  if (startup.data) {
    return <StartupErrorScreen error={startup.data} />;
  }

  return <Frame />;
}

function Frame() {
  const { t } = useTranslation();
  const { pathname } = useLocation();
  const [jobsOpen, setJobsOpen] = useState(false);
  const activeJobs = useActiveJobCount();

  return (
    <div className="flex h-full min-h-0 bg-background text-foreground">
      <aside className="flex w-56 shrink-0 flex-col gap-4 border-r border-sidebar-border bg-sidebar py-4 text-sidebar-foreground">
        <div className="flex items-center gap-2 px-4">
          <Clapperboard className="size-5 text-sidebar-primary" aria-hidden="true" />
          <span className="font-semibold tracking-tight">{t("app.title")}</span>
        </div>
        <nav aria-label={t("nav.label")} className="flex flex-col gap-1 px-2">
          {NAV_ITEMS.map(({ to, labelKey, icon: Icon, owns }) => {
            const current = owns(pathname);
            return (
              <Link
                key={to}
                to={to}
                aria-current={current ? "page" : undefined}
                className={cn(
                  "flex items-center gap-2 rounded-lg px-3 py-2 text-sm font-medium transition-colors",
                  "hover:bg-sidebar-accent hover:text-sidebar-accent-foreground",
                  "focus-visible:outline-2 focus-visible:outline-sidebar-ring",
                  current && "bg-sidebar-accent text-sidebar-accent-foreground",
                )}
              >
                <Icon className="size-4" aria-hidden="true" />
                {t(labelKey)}
              </Link>
            );
          })}
        </nav>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex h-12 shrink-0 items-center justify-end gap-2 border-b px-4">
          <Button
            variant="ghost"
            size="sm"
            aria-haspopup="dialog"
            onClick={() => setJobsOpen(true)}
          >
            {activeJobs > 0 ? (
              <Loader2 className="animate-spin" aria-hidden="true" />
            ) : (
              <ListChecks aria-hidden="true" />
            )}
            {t("jobs.toggle")}
            {activeJobs > 0 ? (
              <Badge title={t("jobs.activeCount", { count: activeJobs })}>{activeJobs}</Badge>
            ) : null}
          </Button>
        </header>
        <MachineWarnings />
        <main className="min-h-0 flex-1 overflow-y-auto">
          <Outlet />
        </main>
      </div>

      <JobsDrawer open={jobsOpen} onOpenChange={setJobsOpen} />
    </div>
  );
}

/** What `doctor` found lacking, as readable warnings (FR-038: ffmpeg is checked at startup). */
function machineWarnings(
  report: DoctorReport,
  t: ReturnType<typeof useTranslation>["t"],
): string[] {
  const warnings: string[] = [];
  const { ffmpeg, keychain } = report;
  if (ffmpeg.error) warnings.push(errorMessage(t, ffmpeg.error));
  else if (!ffmpeg.found) warnings.push(t("banner.ffmpegMissing"));
  else if (!ffmpeg.hasLibass) warnings.push(t("banner.ffmpegNoLibass"));
  if (!keychain.available) {
    warnings.push(
      keychain.error ? errorMessage(t, keychain.error) : t("banner.keychainUnavailable"),
    );
  }
  return warnings;
}

function MachineWarnings() {
  const { t } = useTranslation();
  const doctor = useCommandQuery(queryKeys.doctor(), () => commands.doctor());
  const warnings = doctor.data ? machineWarnings(doctor.data, t) : [];
  if (warnings.length === 0) return null;

  return (
    <div
      role="status"
      aria-label={t("banner.warning")}
      className="flex items-start gap-2 border-b border-warning/30 bg-warning/10 px-4 py-2 text-sm text-warning"
    >
      <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
      <ul className="flex flex-col gap-1">
        {warnings.map((warning) => (
          <li key={warning}>{warning}</li>
        ))}
      </ul>
    </div>
  );
}

/** Shown instead of the screens when the engine could not start (workspace locked, no home...). */
function StartupErrorScreen({ error }: { error: AppError }) {
  const { t } = useTranslation();
  return (
    <div className="flex h-full items-center justify-center bg-background p-6 text-foreground">
      <div
        role="alert"
        className="flex max-w-lg flex-col gap-3 rounded-xl border border-destructive/40 bg-destructive/10 p-6"
      >
        <TriangleAlert className="size-8 text-destructive" aria-hidden="true" />
        <h1 className="text-xl font-semibold tracking-tight">{t("banner.startupError.title")}</h1>
        <p>{errorMessage(t, error)}</p>
        <p className="text-sm text-muted-foreground">{t("banner.startupError.hint")}</p>
      </div>
    </div>
  );
}
