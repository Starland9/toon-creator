import type { AppError, BudgetBlocked, JobDto, Shot, Take } from "@/bindings";
import { isActiveJob } from "@/lib/jobs";
import {
  activeTakeOf,
  type Counter,
  elementJob,
  isStale,
  takeCost,
  takesOf,
  type VideoElementKind,
} from "./storyboard";

/** The two elements the video step makes for a shot, in the order they are made. */
export const VIDEO_KINDS: readonly VideoElementKind[] = ["Video", "LipSync"];

/** The clip is lip-synced when its line is spoken on screen (FR-018): not off screen, not silent. */
export function needsLipSync(shot: Shot): boolean {
  return shot.line != null && !shot.line.offScreen;
}

/** Whether an element is there and up to date. */
function isCurrent(shot: Shot, kind: VideoElementKind): boolean {
  return activeTakeOf(shot, kind) !== undefined && !isStale(shot, kind);
}

/** The shot has its final video: its clip, and, for a line spoken on screen, the lip-sync of it. */
function hasFinalVideo(shot: Shot): boolean {
  return isCurrent(shot, "Video") && (!needsLipSync(shot) || isCurrent(shot, "LipSync"));
}

// -------------------------------------------------------------------------------- progress

/** How far the video step is. */
export interface VideoProgress {
  /** The shots that have their clip (made or imported) and up to date. */
  videos: Counter;
  /** The shots with a line on screen whose lip-sync is there and made from the clip in use. */
  lipsyncs: Counter;
  /** Elements still to make (missing, or out of date). */
  missing: number;
  /** Every shot has its final video. */
  complete: boolean;
}

/**
 * The clips and lip-syncs that are there, from the shots as the engine saved them. It only
 * serves to show the progress and to offer to continue: **the engine decides what is left to
 * make** (`video_generate`) and when the episode moves on to the assembly.
 */
export function videoProgress(shots: readonly Shot[]): VideoProgress {
  const speaking = shots.filter(needsLipSync);
  const videos = {
    done: shots.filter((shot) => isCurrent(shot, "Video")).length,
    total: shots.length,
  };
  const lipsyncs = {
    done: speaking.filter((shot) => isCurrent(shot, "Video") && isCurrent(shot, "LipSync")).length,
    total: speaking.length,
  };
  const missing = videos.total - videos.done + (lipsyncs.total - lipsyncs.done);
  return { videos, lipsyncs, missing, complete: shots.length > 0 && shots.every(hasFinalVideo) };
}

/**
 * The take to watch for a shot: the lip-synced version when there is one that is up to date
 * (the one the montage uses), else the clip.
 */
export function finalTakeOf(shot: Shot): Take | undefined {
  const lipsync = activeTakeOf(shot, "LipSync");
  if (lipsync && !isStale(shot, "LipSync")) return lipsync;
  return activeTakeOf(shot, "Video");
}

// ------------------------------------------------------------------------------------ cost

/** Whether a job holds money: it is going, or it waits for the user's decision. */
function holdsMoney(job: JobDto): boolean {
  return isActiveJob(job) || job.state === "needs_attention";
}

/**
 * What the video step has cost so far on these shots: every clip and lip-sync that was paid for
 * (the ones that were replaced too: they were billed) plus what the jobs in progress hold. A take
 * that was imported or served by the cache is free. It adds up figures the engine gave (the cost
 * of a take, the estimate of a job): the amounts themselves are not computed here.
 */
export function committedCost(shots: readonly Shot[], jobs: readonly JobDto[]): number {
  const ids = new Set(shots.map((shot) => shot.id));
  let total = 0;
  for (const shot of shots) {
    for (const kind of VIDEO_KINDS) {
      for (const take of takesOf(shot, kind)) {
        const cost = takeCost(take);
        if ("micros" in cost) total += cost.micros;
      }
    }
  }
  for (const job of jobs) {
    const isVideoStep = job.capability === "Video" || job.capability === "LipSync";
    if (isVideoStep && job.shotId && ids.has(job.shotId) && holdsMoney(job)) total += job.estimated;
  }
  return total;
}

// ------------------------------------------------------------------------------------ state

/**
 * Where one element of a shot is:
 *
 * * `done`: the take is there and up to date;
 * * `waiting` / `running`: its job is in the queue / going;
 * * `finishing`: its job succeeded and the take is not in the shot yet (the screen is catching up);
 * * `attention`: the result is uncertain, the user decides (jobs drawer);
 * * `failed`: its last job failed and no take was made since;
 * * `stale`: there, but the engine flagged it « to regenerate »;
 * * `afterClip`: a lip-sync that waits for its clip;
 * * `todo`: nothing yet, nothing going.
 */
export type StepPhase =
  | "done"
  | "waiting"
  | "running"
  | "finishing"
  | "attention"
  | "failed"
  | "stale"
  | "afterClip"
  | "todo";

/** One element of a shot: where it is, the job that says so, the take in use. */
export interface StepState {
  phase: StepPhase;
  job?: JobDto;
  take?: Take;
}

/** The state of the clip or of the lip-sync of a shot, from the jobs of the episode. */
export function stepState(shot: Shot, kind: VideoElementKind, jobs: readonly JobDto[]): StepState {
  const take = activeTakeOf(shot, kind);
  const job = elementJob(jobs, shot, kind);
  if (job) {
    switch (job.state) {
      case "failed":
        return { phase: "failed", job, take };
      case "needs_attention":
        return { phase: "attention", job, take };
      case "queued":
        return { phase: "waiting", job, take };
      default:
        return { phase: "running", job, take };
    }
  }
  // A job that succeeded, but whose take the screen has not loaded yet.
  const finished = jobs.find(
    (candidate) =>
      candidate.shotId === shot.id &&
      candidate.capability === kind &&
      candidate.state === "succeeded" &&
      candidate.resultTakeId != null &&
      !takesOf(shot, kind).some((known) => known.id === candidate.resultTakeId),
  );
  if (finished) return { phase: "finishing", job: finished, take };
  if (take) return { phase: isStale(shot, kind) ? "stale" : "done", take };
  if (kind === "LipSync" && !isCurrent(shot, "Video")) return { phase: "afterClip" };
  return { phase: "todo" };
}

// ------------------------------------------------------------------------------------ time

/** `125` seconds as `2:05`, `3725` as `1:02:05`. */
export function formatElapsed(seconds: number): string {
  const total = Math.max(0, Math.floor(seconds));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const rest = String(total % 60).padStart(2, "0");
  return hours > 0 ? `${hours}:${String(minutes).padStart(2, "0")}:${rest}` : `${minutes}:${rest}`;
}

/** The seconds since `timestamp` (an ISO date) at `nowMs`; `0` for a date that cannot be read. */
export function secondsSince(timestamp: string, nowMs: number): number {
  const start = Date.parse(timestamp);
  return Number.isNaN(start) ? 0 : Math.max(0, (nowMs - start) / 1000);
}

// ------------------------------------------------------------------------------------ cap

function amountOf(error: AppError, name: string): number {
  const value = error.params[name];
  return typeof value === "number" ? value : 0;
}

/**
 * The refusal an error of `BudgetExceeded` describes (`cap`, `spent`, `reserved`, `estimate`), in
 * the shape of `budget://blocked`, so that the « cap reached » dialog can open from the answer of
 * a command as well as from the event. `null` for any other error.
 */
export function budgetBlockedFrom(episodeId: string, error: AppError): BudgetBlocked | null {
  if (error.kind !== "BudgetExceeded") return null;
  return {
    episodeId,
    cap: amountOf(error, "cap"),
    spent: amountOf(error, "spent"),
    reserved: amountOf(error, "reserved"),
    estimate: amountOf(error, "estimate"),
  };
}
