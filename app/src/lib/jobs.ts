import { type UseQueryResult, useQuery, useQueryClient } from "@tanstack/react-query";
import { type AppError, commands, type JobDto, type JobState } from "@/bindings";
import { type JobFilter, queryKeys } from "@/lib/ipc";

/** The states in which a job is still going: it can be cancelled and it holds reserved money. */
export const ACTIVE_JOB_STATES: readonly JobState[] = [
  "queued",
  "submitting",
  "submitted",
  "running",
  "downloading",
];

/** How the jobs drawer groups the states. */
export type JobGroup = "attention" | "active" | "failed" | "succeeded" | "cancelled";

/** The groups in the order the drawer shows them: what needs the user comes first. */
export const JOB_GROUPS: readonly JobGroup[] = [
  "attention",
  "active",
  "failed",
  "succeeded",
  "cancelled",
];

export function isActiveJob(job: Pick<JobDto, "state">): boolean {
  return ACTIVE_JOB_STATES.includes(job.state);
}

export function jobGroup(state: JobState): JobGroup {
  switch (state) {
    case "needs_attention":
      return "attention";
    case "failed":
      return "failed";
    case "succeeded":
      return "succeeded";
    case "cancelled":
      return "cancelled";
    default:
      return "active";
  }
}

function timeOf(timestamp: string): number {
  const time = Date.parse(timestamp);
  return Number.isNaN(time) ? 0 : time;
}

/**
 * `jobs` with `job` added or replaced, most recently changed first. An event older than what
 * the list already knows about that job is ignored (events can overtake each other).
 */
export function upsertJob(jobs: readonly JobDto[] | undefined, job: JobDto): JobDto[] {
  const current = jobs ?? [];
  const known = current.find((candidate) => candidate.id === job.id);
  if (known && timeOf(known.updatedAt) > timeOf(job.updatedAt)) return [...current];
  const others = current.filter((candidate) => candidate.id !== job.id);
  return [job, ...others].sort((a, b) => timeOf(b.updatedAt) - timeOf(a.updatedAt));
}

/** The jobs split by group, in display order, without the empty groups. */
export function groupJobs(jobs: readonly JobDto[]): { group: JobGroup; jobs: JobDto[] }[] {
  return JOB_GROUPS.map((group) => ({
    group,
    jobs: jobs.filter((job) => jobGroup(job.state) === group),
  })).filter((entry) => entry.jobs.length > 0);
}

/**
 * The i18n key explaining a job failure, from the provider error code stored on the job
 * (`no_credit` gives `errors.provider.noCredit`), or `null` for a code the UI does not know.
 */
export function jobErrorKey(errorKind: string | null): string | null {
  if (!errorKind || !/^[a-z]+(_[a-z]+)*$/.test(errorKind)) return null;
  const camel = errorKind.replace(/_([a-z])/g, (_match, letter: string) => letter.toUpperCase());
  return `errors.provider.${camel}`;
}

/**
 * The jobs of `filter`, most recent first.
 *
 * Until the `jobs_list` command exists (T048) the list is fed only by the `job://updated`
 * events (`lib/events.ts` writes them into this very query), so it holds the jobs seen since the
 * app started. T048: replace `initialData` by `queryFn: () => commands.jobsList(filter)`, and
 * drop `staleTime`.
 */
export function useJobs(filter: JobFilter = {}): UseQueryResult<JobDto[], AppError> {
  const client = useQueryClient();
  const queryKey = queryKeys.jobs(filter);
  return useQuery<JobDto[], AppError>({
    queryKey,
    queryFn: () => client.getQueryData<JobDto[]>(queryKey) ?? [],
    initialData: [],
    staleTime: Number.POSITIVE_INFINITY,
  });
}

/** How many jobs are going right now (the badge of the top bar). */
export function useActiveJobCount(): number {
  const { data } = useJobs();
  return (data ?? []).filter(isActiveJob).length;
}

/** What the user may do to a job; an action is `undefined` while its command does not exist. */
export interface JobActions {
  /** `job_cancel`. */
  cancel?: (jobId: string) => Promise<unknown>;
  /** `job_resolve_ambiguous`: `retry` risks paying twice, the caller confirms it first. */
  resolveAmbiguous?: (jobId: string, action: "retry" | "abandon") => Promise<unknown>;
}

/** The commands of T048, looked up at run time because `bindings.ts` does not have them yet. */
interface PendingJobCommands {
  jobCancel?: (jobId: string) => Promise<unknown>;
  jobResolveAmbiguous?: (jobId: string, action: "retry" | "abandon") => Promise<unknown>;
}

/**
 * The job actions the shell offers. T048: once `jobCancel` and `jobResolveAmbiguous` are in
 * `bindings.ts`, call `commands.jobCancel(jobId)` / `commands.jobResolveAmbiguous(jobId, action)`
 * directly here and drop the run-time lookup: the drawer needs no other change.
 */
export function useJobActions(): JobActions {
  const pending = commands as unknown as PendingJobCommands;
  const { jobCancel, jobResolveAmbiguous } = pending;
  return {
    cancel: typeof jobCancel === "function" ? (jobId) => jobCancel.call(pending, jobId) : undefined,
    resolveAmbiguous:
      typeof jobResolveAmbiguous === "function"
        ? (jobId, action) => jobResolveAmbiguous.call(pending, jobId, action)
        : undefined,
  };
}
