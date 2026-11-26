import { cn } from "cn";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import type { JobDto } from "@/bindings";
import { CostBadge } from "@/components/CostBadge";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { errorMessage } from "@/lib/ipc";
import {
  groupJobs,
  isActiveJob,
  type JobActions,
  type JobGroup,
  jobErrorKey,
  useJobActions,
  useJobs,
} from "@/lib/jobs";

const GROUP_ACCENT: Record<JobGroup, string> = {
  attention: "text-warning",
  active: "text-foreground",
  failed: "text-destructive",
  succeeded: "text-muted-foreground",
  cancelled: "text-muted-foreground",
};

const STATE_BADGE: Record<JobDto["state"], "default" | "secondary" | "destructive" | "outline"> = {
  queued: "outline",
  submitting: "secondary",
  submitted: "secondary",
  running: "default",
  downloading: "default",
  succeeded: "secondary",
  failed: "destructive",
  cancelled: "outline",
  needs_attention: "destructive",
};

interface JobsDrawerProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/**
 * The side drawer of the generation jobs, grouped by state: what needs the user first, then what
 * is running, failed, done and cancelled. It shows the jobs of `useJobs` (loaded by `jobs_list`,
 * then fed by `job://updated`). A job that is going can be cancelled; one whose billing is
 * uncertain is either abandoned (its reservation is released) or retried after a warning that
 * the provider may bill it twice (FR-027): the engine never retries it by itself.
 */
export function JobsDrawer({ open, onOpenChange }: JobsDrawerProps) {
  const { t } = useTranslation();
  const { data: jobs = [] } = useJobs();
  const actions = useJobActions();
  const [retrying, setRetrying] = useState<JobDto | null>(null);
  const groups = groupJobs(jobs);

  /** Runs a job command; a refusal is shown as a toast (the jobs refresh by their own events). */
  async function run(action: () => Promise<unknown>) {
    try {
      await action();
    } catch (error) {
      toast.error(errorMessage(t, error));
    }
  }

  return (
    <>
      <Sheet open={open} onOpenChange={onOpenChange}>
        <SheetContent side="right" className="w-full sm:max-w-md">
          <SheetHeader>
            <SheetTitle>{t("jobs.title")}</SheetTitle>
            <SheetDescription>{t("jobs.description")}</SheetDescription>
          </SheetHeader>
          <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto px-4 pb-4">
            {groups.length === 0 ? (
              <p className="text-sm text-muted-foreground">{t("jobs.empty")}</p>
            ) : (
              groups.map(({ group, jobs: groupJobsList }) => (
                <JobGroupSection
                  key={group}
                  group={group}
                  jobs={groupJobsList}
                  actions={actions}
                  onRun={run}
                  onRetry={setRetrying}
                />
              ))
            )}
          </div>
        </SheetContent>
      </Sheet>
      <Dialog open={retrying !== null} onOpenChange={(next) => !next && setRetrying(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("jobs.retryConfirm.title")}</DialogTitle>
            <DialogDescription>{t("jobs.retryConfirm.body")}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={() => setRetrying(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                const job = retrying;
                setRetrying(null);
                if (job) void run(() => actions.resolveAmbiguous(job.id, "retry"));
              }}
            >
              {t("jobs.retryConfirm.confirm")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

interface JobGroupSectionProps {
  group: JobGroup;
  jobs: JobDto[];
  actions: JobActions;
  onRun: (action: () => Promise<unknown>) => Promise<void>;
  onRetry: (job: JobDto) => void;
}

function JobGroupSection({ group, jobs, actions, onRun, onRetry }: JobGroupSectionProps) {
  const { t } = useTranslation();
  const headingId = useId();

  return (
    <section aria-labelledby={headingId} className="flex flex-col gap-2">
      <div className="flex items-baseline gap-1.5">
        <h3
          id={headingId}
          className={cn("text-xs font-semibold tracking-wide uppercase", GROUP_ACCENT[group])}
        >
          {t(`jobs.group.${group}`)}
        </h3>
        <span className="text-xs text-muted-foreground">({jobs.length})</span>
      </div>
      <ul className="flex flex-col gap-2">
        {jobs.map((job) => (
          <li key={job.id}>
            <JobRow job={job} actions={actions} onRun={onRun} onRetry={onRetry} />
          </li>
        ))}
      </ul>
    </section>
  );
}

interface JobRowProps {
  job: JobDto;
  actions: JobActions;
  onRun: (action: () => Promise<unknown>) => Promise<void>;
  onRetry: (job: JobDto) => void;
}

function JobRow({ job, actions, onRun, onRetry }: JobRowProps) {
  const { t, i18n } = useTranslation();
  const { cancel, resolveAmbiguous } = actions;
  const errorKey = jobErrorKey(job.errorKind);
  // An uncertain job already says so in its notice: do not repeat it.
  const uncertain = job.state === "needs_attention" && job.errorKind === "ambiguous";
  const known = errorKey !== null && i18n.exists(errorKey);
  const failure = uncertain ? null : known ? t(errorKey) : (job.errorMessage ?? null);

  return (
    <article className="flex flex-col gap-2 rounded-lg border bg-card p-3 text-sm">
      <header className="flex items-start justify-between gap-2">
        <div className="min-w-0">
          <p className="font-medium">{t(`capabilities.${job.capability}`)}</p>
          <p
            className="truncate text-xs text-muted-foreground"
            title={`${job.provider} · ${job.model}`}
          >
            <span>{job.model}</span> · {job.provider}
          </p>
        </div>
        <Badge variant={STATE_BADGE[job.state]}>{t(`jobs.state.${job.state}`)}</Badge>
      </header>

      <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
        {job.actual === null ? (
          <CostBadge micros={job.estimated} kind="estimated" />
        ) : (
          <CostBadge micros={job.actual} kind="actual" />
        )}
        <span>{t("jobs.attempts", { count: job.attempts })}</span>
      </div>

      {job.state === "needs_attention" ? (
        <p className="text-xs text-warning">{t("jobs.attentionNotice")}</p>
      ) : null}
      {failure ? (
        <p className="text-xs text-destructive" title={job.errorMessage ?? undefined}>
          {failure}
        </p>
      ) : null}

      {isActiveJob(job) ? (
        <div className="flex justify-end">
          <Button size="sm" variant="outline" onClick={() => void onRun(() => cancel(job.id))}>
            {t("jobs.cancel")}
          </Button>
        </div>
      ) : null}
      {job.state === "needs_attention" ? (
        <div className="flex justify-end gap-2">
          <Button
            size="sm"
            variant="outline"
            onClick={() => void onRun(() => resolveAmbiguous(job.id, "abandon"))}
          >
            {t("jobs.abandon")}
          </Button>
          <Button size="sm" variant="destructive" onClick={() => onRetry(job)}>
            {t("jobs.retry")}
          </Button>
        </div>
      ) : null}
    </article>
  );
}
