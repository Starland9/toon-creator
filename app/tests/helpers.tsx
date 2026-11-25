import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render } from "@testing-library/react";
import type { ReactElement } from "react";
import type { AppError, JobDto } from "@/bindings";

/** A query client for one test: no retries, nothing cached across tests. */
export function createTestQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
}

export function renderWithClient(ui: ReactElement, client: QueryClient = createTestQueryClient()) {
  return { client, ...render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>) };
}

export function makeError(overrides: Partial<AppError> = {}): AppError {
  return {
    kind: "Internal",
    message: "boom",
    i18nKey: "errors.internal",
    params: {},
    ...overrides,
  };
}

export function makeJob(overrides: Partial<JobDto> = {}): JobDto {
  return {
    id: "0193b2c4-0000-7000-8000-0000000000a1",
    episodeId: "0193b2c4-0000-7000-8000-0000000000e1",
    seriesId: "0193b2c4-0000-7000-8000-0000000000b1",
    shotId: null,
    capability: "Video",
    provider: "fal",
    model: "some-model",
    state: "running",
    attempts: 1,
    estimated: 1_500_000,
    actual: null,
    errorKind: null,
    errorMessage: null,
    resultTakeId: null,
    createdAt: "2026-11-26T10:00:00Z",
    updatedAt: "2026-11-26T10:00:05Z",
    ...overrides,
  };
}

/** Collapses the no-break and narrow no-break spaces `Intl` puts in French amounts. */
export function plainSpaces(text: string): string {
  return text.replace(/[  ]/g, " ");
}
