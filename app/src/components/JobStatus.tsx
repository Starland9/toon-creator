import { cn } from "cn";
import {
  Ban,
  CircleAlert,
  CircleCheck,
  CircleX,
  Clock,
  Loader2,
  type LucideIcon,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import type { JobDto, JobState } from "@/bindings";
import { jobErrorKey } from "@/lib/jobs";

const ICONS: Record<JobState, LucideIcon> = {
  queued: Clock,
  submitting: Loader2,
  submitted: Loader2,
  running: Loader2,
  downloading: Loader2,
  succeeded: CircleCheck,
  failed: CircleX,
  cancelled: Ban,
  needs_attention: CircleAlert,
};

const TONES: Record<JobState, string> = {
  queued: "text-muted-foreground",
  submitting: "text-primary",
  submitted: "text-primary",
  running: "text-primary",
  downloading: "text-primary",
  succeeded: "text-success",
  failed: "text-destructive",
  cancelled: "text-muted-foreground",
  needs_attention: "text-warning",
};

/** The states in which the job is working: its icon turns. */
const SPINNING: readonly JobState[] = ["submitting", "submitted", "running", "downloading"];

interface JobStatusProps {
  job: JobDto;
  className?: string;
}

/**
 * Where a generation job is, as a line: its state (waiting, running, failed, to check...) and,
 * for a job that failed or whose billing is uncertain, what to know about it. The `job://updated`
 * events keep it live; the engine decides the state (`NeedsAttention` is never retried by itself).
 */
export function JobStatus({ job, className }: JobStatusProps) {
  const { t, i18n } = useTranslation();
  const Icon = ICONS[job.state];
  const errorKey = jobErrorKey(job.errorKind);
  const reason =
    job.state === "failed"
      ? errorKey && i18n.exists(errorKey)
        ? t(errorKey)
        : (job.errorMessage ?? t("errors.internal"))
      : job.state === "needs_attention"
        ? t("jobs.attentionNotice")
        : null;

  return (
    <div
      role="status"
      data-state={job.state}
      className={cn("flex flex-col gap-0.5 text-xs", TONES[job.state], className)}
    >
      <p className="flex items-center gap-1.5 font-medium">
        <Icon
          className={cn("size-3.5 shrink-0", SPINNING.includes(job.state) && "animate-spin")}
          aria-hidden="true"
        />
        {t(`jobs.state.${job.state}`)}
      </p>
      {reason ? (
        <p className="text-pretty" title={job.errorMessage ?? undefined}>
          {reason}
        </p>
      ) : null}
    </div>
  );
}
