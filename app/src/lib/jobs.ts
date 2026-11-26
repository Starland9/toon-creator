import { type QueryClient, type UseQueryResult, useQueryClient } from "@tanstack/react-query";
import { type AppError, commands, type JobDto, type JobState } from "@/bindings";
import { type JobFilter, queryKeys, useCommandQuery } from "@/lib/ipc";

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
 * What an unfiltered list of jobs may go without a reload: the `job://updated` events keep it
 * up to date (`rememberJob`), the reload only heals what an event could not (a missed one).
 */
const ALL_JOBS_STALE_MS = 30_000;

/**
 * The jobs of `filter` (`jobs_list`), most recent first. The first load comes from the shell; the
 * unfiltered list is then kept up to date by the `job://updated` events (which write into it),
 * and a filtered one is reloaded by each of them (`lib/events.ts`).
 */
export function useJobs(filter: JobFilter = {}): UseQueryResult<JobDto[], AppError> {
  const unfiltered = filter.episodeId === undefined && (filter.states ?? []).length === 0;
  return useCommandQuery<JobDto[]>(
    queryKeys.jobs(filter),
    async () =>
      sortedByUpdate(await commands.jobsList(filter.episodeId ?? null, filter.states ?? null)),
    { staleTime: unfiltered ? ALL_JOBS_STALE_MS : 0 },
  );
}

/** `jobs` most recently changed first (the shell lists them oldest first). */
function sortedByUpdate(jobs: readonly JobDto[]): JobDto[] {
  return [...jobs].sort((a, b) => timeOf(b.updatedAt) - timeOf(a.updatedAt));
}

/**
 * What the app does when it learns that a job changed (an event, or the answer of a job
 * command): the job joins the unfiltered list, the filtered lists reload, and so does its episode
 * (a new take, a new cost).
 */
export function rememberJob(queryClient: QueryClient, job: JobDto): void {
  queryClient.setQueryData<JobDto[]>(queryKeys.jobs(), (jobs) => upsertJob(jobs, job));
  // Filtered lists (`{ episodeId }`...) cannot be patched without knowing the filter: reload them.
  void queryClient.invalidateQueries({
    queryKey: ["jobs"],
    predicate: (query) => JSON.stringify(query.queryKey) !== JSON.stringify(queryKeys.jobs()),
  });
  void queryClient.invalidateQueries({ queryKey: queryKeys.episode(job.episodeId) });
  // A job that ended may have added a row to the ledger (the spending screen).
  if (!isActiveJob(job)) void queryClient.invalidateQueries({ queryKey: queryKeys.ledgerAll() });
}

/** How many jobs are going right now (the badge of the top bar). */
export function useActiveJobCount(): number {
  const { data } = useJobs();
  return (data ?? []).filter(isActiveJob).length;
}

/** What the user may do to a job. Each answers with the job as it is afterwards. */
export interface JobActions {
  /** `job_cancel`. */
  cancel: (jobId: string) => Promise<JobDto>;
  /** `job_resolve_ambiguous`: `retry` risks paying twice, the caller confirms it first. */
  resolveAmbiguous: (jobId: string, action: "retry" | "abandon") => Promise<JobDto>;
}

/**
 * The job commands of the shell. The job each one answers with is remembered at once
 * (`rememberJob`), without waiting for its `job://updated` event.
 */
export function useJobActions(): JobActions {
  const queryClient = useQueryClient();
  const remember = async (answer: Promise<JobDto>) => {
    const job = await answer;
    rememberJob(queryClient, job);
    return job;
  };
  return {
    cancel: (jobId) => remember(commands.jobCancel(jobId)),
    resolveAmbiguous: (jobId, action) => remember(commands.jobResolveAmbiguous(jobId, action)),
  };
}
