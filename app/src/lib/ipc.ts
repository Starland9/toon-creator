import {
  type MutationKey,
  QueryClient,
  type QueryKey,
  type UseMutationOptions,
  type UseMutationResult,
  type UseQueryOptions,
  type UseQueryResult,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import type { TFunction } from "i18next";
import type { AppError, Capability } from "@/bindings";
import i18n from "@/i18n";
import { formatUsd } from "@/lib/money";

// --------------------------------------------------------------------------------- errors

/** The i18n key of the generic message, used when nothing more precise can be said. */
export const INTERNAL_ERROR_KEY = "errors.internal";

/** Whether `value` is the `{ kind, message, i18nKey, params }` error every command rejects with. */
export function isAppError(value: unknown): value is AppError {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Record<string, unknown>;
  return (
    typeof candidate.kind === "string" &&
    typeof candidate.message === "string" &&
    typeof candidate.i18nKey === "string" &&
    typeof candidate.params === "object" &&
    candidate.params !== null
  );
}

/**
 * Whatever a command (or the IPC layer itself) rejected with, as an `AppError`: the shell's
 * error as is, anything else (a JS `Error`, a string, a webview failure) as an internal error.
 */
export function toAppError(error: unknown): AppError {
  if (isAppError(error)) return error;
  let message = "unknown error";
  if (error instanceof Error) message = error.message;
  else if (typeof error === "string") message = error;
  return { kind: "Internal", message, i18nKey: INTERNAL_ERROR_KEY, params: {} };
}

/** Params of an `errors.budgetExceeded` error that are amounts in micro-dollars. */
const BUDGET_AMOUNT_PARAMS = ["cap", "spent", "reserved", "estimate", "missing"] as const;

/** A list of names or numbers (`characters`): a message can show it, joined. */
function isScalarList(value: unknown): value is Array<string | number> {
  return (
    Array.isArray(value) &&
    value.length > 0 &&
    value.every((item) => typeof item === "string" || typeof item === "number")
  );
}

/** The params as `i18next` can interpolate them: scalars only, amounts formatted as dollars. */
function interpolationParams(error: AppError): Record<string, string | number | boolean> {
  const params: Record<string, string | number | boolean> = {};
  for (const [name, value] of Object.entries(error.params)) {
    if (value === null) params[name] = "";
    else if (isScalarList(value))
      params[name] = value.join(", "); // `characters: ["Bleu", "Mr Lonely"]`
    else if (typeof value === "object")
      continue; // lists of objects (`violations`) are shown by the screens
    else params[name] = value;
  }
  if (error.i18nKey === "errors.budgetExceeded") {
    for (const name of BUDGET_AMOUNT_PARAMS) {
      const value = error.params[name];
      if (typeof value === "number") params[name] = formatUsd(value, i18n.language);
    }
  }
  return params;
}

/**
 * The message to show for an error: the translation of its `i18nKey`, interpolated with its
 * `params`. The technical `message` is never shown (it is English, for the logs). A key the UI
 * does not know yet gives the generic message, a missing param gives an empty string.
 */
export function errorMessage(t: TFunction, error: unknown): string {
  const appError = toAppError(error);
  return t(appError.i18nKey, {
    ...interpolationParams(appError),
    defaultValue: t(INTERNAL_ERROR_KEY),
    interpolation: { escapeValue: false, missingInterpolationHandler: () => "" },
  });
}

// ---------------------------------------------------------------------------- query keys

/** What `jobs_list` can be filtered by (contracts/tauri-commands.md). */
export interface JobFilter {
  episodeId?: string;
  states?: string[];
}

/**
 * The query keys of the app: the same everywhere, so that events and mutations invalidate what
 * the screens show. A key is a prefix of the more precise ones (`["series"]` covers
 * `["series", id]`).
 */
export const queryKeys = {
  startupError: () => ["startupError"] as const,
  doctor: () => ["doctor"] as const,
  mediaBaseUrl: () => ["mediaBaseUrl"] as const,
  series: () => ["series"] as const,
  seriesDetail: (seriesId: string) => ["series", seriesId] as const,
  episode: (episodeId: string) => ["episode", episodeId] as const,
  jobs: (filter: JobFilter = {}) => ["jobs", filter] as const,
  settings: () => ["settings"] as const,
  catalog: (capability?: Capability) => ["catalog", capability ?? "all"] as const,
  /** Every `catalog(...)` query: what a service offers changes when its key is added or removed. */
  catalogAll: () => ["catalog"] as const,
  catalogWarnings: () => ["catalogWarnings"] as const,
  providers: () => ["providers"] as const,
  defaultModel: (capability: Capability) => ["defaultModel", capability] as const,
};

// ------------------------------------------------------------------------------- client

/** The query client of the app. Commands are local and fast: no retry; data is reloaded when the window regains focus. */
export function createQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
}

export const queryClient = createQueryClient();

// ---------------------------------------------------------------------------------- hooks

type QueryExtras<T> = Omit<UseQueryOptions<T, AppError>, "queryKey" | "queryFn">;

/**
 * A TanStack query over a command (`useCommandQuery(queryKeys.settings(), () => commands.settingsGet())`).
 * Its `error` is always an `AppError`, whatever the command rejected with.
 */
export function useCommandQuery<T>(
  key: QueryKey,
  command: () => Promise<T>,
  options: QueryExtras<T> = {},
): UseQueryResult<T, AppError> {
  return useQuery<T, AppError>({
    ...options,
    queryKey: key,
    queryFn: async () => {
      try {
        return await command();
      } catch (error) {
        throw toAppError(error);
      }
    },
  });
}

interface CommandMutationOptions<TData, TVariables>
  extends Omit<UseMutationOptions<TData, AppError, TVariables>, "mutationFn"> {
  /** Queries to reload once the command succeeded (`queryKeys.series()`...). */
  invalidates?: readonly QueryKey[];
  mutationKey?: MutationKey;
}

/**
 * A TanStack mutation over a command (`useCommandMutation((name: string) => commands.seriesCreate(name))`).
 * Its `error` is always an `AppError`; `invalidates` lists the queries to reload on success.
 */
export function useCommandMutation<TData, TVariables = void>(
  command: (variables: TVariables) => Promise<TData>,
  options: CommandMutationOptions<TData, TVariables> = {},
): UseMutationResult<TData, AppError, TVariables> {
  const queryClient = useQueryClient();
  const { invalidates = [], onSuccess, ...rest } = options;
  return useMutation<TData, AppError, TVariables>({
    ...rest,
    mutationFn: async (variables) => {
      try {
        return await command(variables);
      } catch (error) {
        throw toAppError(error);
      }
    },
    onSuccess: async (data, variables, onMutateResult, context) => {
      await Promise.all(invalidates.map((queryKey) => queryClient.invalidateQueries({ queryKey })));
      await onSuccess?.(data, variables, onMutateResult, context);
    },
  });
}
