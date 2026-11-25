import { QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { TooltipProvider } from "@/components/ui/tooltip";
import { createTestQueryClient, makeJob } from "./helpers";

const mocks = vi.hoisted(() => ({
  commands: {} as Record<string, unknown>,
}));
vi.mock("@/bindings", () => ({ commands: mocks.commands }));

import { JobsDrawer } from "@/components/JobsDrawer";
import i18n from "@/i18n";
import { queryKeys } from "@/lib/ipc";
import { groupJobs, upsertJob } from "@/lib/jobs";

function renderDrawer(jobs: ReturnType<typeof makeJob>[]) {
  const client = createTestQueryClient();
  client.setQueryData(queryKeys.jobs(), jobs);
  const view = render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <JobsDrawer open onOpenChange={() => undefined} />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { client, ...view };
}

afterEach(() => {
  for (const key of Object.keys(mocks.commands)) delete mocks.commands[key];
});

describe("upsertJob", () => {
  it("adds a new job and replaces a known one, newest first", () => {
    const a = makeJob({ id: "a", updatedAt: "2026-11-26T10:00:00Z" });
    const b = makeJob({ id: "b", updatedAt: "2026-11-26T10:00:10Z" });

    const list = upsertJob(upsertJob(undefined, a), b);
    expect(list.map((job) => job.id)).toEqual(["b", "a"]);

    const updated = upsertJob(list, {
      ...a,
      state: "succeeded",
      updatedAt: "2026-11-26T10:01:00Z",
    });
    expect(updated.map((job) => job.id)).toEqual(["a", "b"]);
    expect(updated[0]?.state).toBe("succeeded");
  });

  it("ignores an event older than what it already knows", () => {
    const fresh = makeJob({ id: "a", state: "succeeded", updatedAt: "2026-11-26T10:05:00Z" });
    const stale = makeJob({ id: "a", state: "running", updatedAt: "2026-11-26T10:00:00Z" });

    expect(upsertJob([fresh], stale)[0]?.state).toBe("succeeded");
  });
});

describe("groupJobs", () => {
  it("puts every state in one of the groups, jobs that need the user first", () => {
    const jobs = [
      makeJob({ id: "1", state: "queued" }),
      makeJob({ id: "2", state: "running" }),
      makeJob({ id: "3", state: "needs_attention" }),
      makeJob({ id: "4", state: "failed" }),
      makeJob({ id: "5", state: "succeeded" }),
      makeJob({ id: "6", state: "cancelled" }),
      makeJob({ id: "7", state: "downloading" }),
    ];

    const groups = groupJobs(jobs);

    expect(groups.map((group) => group.group)).toEqual([
      "attention",
      "active",
      "failed",
      "succeeded",
      "cancelled",
    ]);
    expect(
      groups
        .find((g) => g.group === "active")
        ?.jobs.map((j) => j.id)
        .sort(),
    ).toEqual(["1", "2", "7"]);
  });

  it("leaves out the groups with no job", () => {
    expect(groupJobs([makeJob({ state: "running" })]).map((g) => g.group)).toEqual(["active"]);
    expect(groupJobs([])).toEqual([]);
  });
});

describe("JobsDrawer", () => {
  it("says so when there is no job", () => {
    renderDrawer([]);

    expect(screen.getByRole("dialog", { name: "Travaux" })).toBeInTheDocument();
    expect(screen.getByText("Aucun travail pour le moment.")).toBeInTheDocument();
  });

  it("lists the jobs grouped by state, with their cost", () => {
    renderDrawer([
      makeJob({
        id: "1",
        state: "running",
        capability: "Video",
        model: "model-a",
        estimated: 1_500_000,
      }),
      makeJob({
        id: "2",
        state: "succeeded",
        capability: "Voice",
        model: "model-b",
        estimated: 100_000,
        actual: 90_000,
      }),
      makeJob({
        id: "3",
        state: "failed",
        capability: "Image",
        model: "model-c",
        errorMessage: "the key was rejected",
      }),
    ]);

    const active = screen.getByRole("region", { name: "En cours" });
    expect(within(active).getByText("model-a")).toBeInTheDocument();
    expect(within(active).getByText("Vidéo")).toBeInTheDocument();
    const done = screen.getByRole("region", { name: "Terminés" });
    expect(within(done).getByText("model-b")).toBeInTheDocument();
    expect(within(done).getByText(/0,09/)).toHaveAttribute("data-kind", "actual");
    const failed = screen.getByRole("region", { name: "Échoués" });
    expect(within(failed).getByText("the key was rejected")).toBeInTheDocument();
  });

  it("follows the language", async () => {
    renderDrawer([makeJob({ state: "running" })]);

    await act(async () => {
      await i18n.changeLanguage("en");
    });

    expect(screen.getByRole("dialog", { name: "Jobs" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "In progress" })).toBeInTheDocument();
  });

  it("hides the cancel button while the command does not exist", () => {
    renderDrawer([makeJob({ state: "running" })]);

    expect(screen.queryByRole("button", { name: "Annuler" })).not.toBeInTheDocument();
  });

  it("shows a cancel button on jobs in progress once the command exists, and calls it", async () => {
    const jobCancel = vi.fn().mockResolvedValue(makeJob({ state: "cancelled" }));
    mocks.commands.jobCancel = jobCancel;
    const running = makeJob({ id: "run-1", state: "running" });
    renderDrawer([running, makeJob({ id: "done-1", state: "succeeded" })]);

    const buttons = screen.getAllByRole("button", { name: "Annuler" });
    expect(buttons).toHaveLength(1);
    await userEvent.click(buttons[0] as HTMLElement);

    await waitFor(() => expect(jobCancel).toHaveBeenCalledWith("run-1"));
  });

  it("asks for confirmation before retrying a job whose billing is uncertain", async () => {
    const resolve = vi.fn().mockResolvedValue(makeJob({ state: "queued" }));
    mocks.commands.jobResolveAmbiguous = resolve;
    renderDrawer([makeJob({ id: "amb-1", state: "needs_attention", errorKind: "ambiguous" })]);

    expect(screen.getByText(/résultat incertain/i)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Réessayer" }));
    expect(resolve).not.toHaveBeenCalled();
    await userEvent.click(await screen.findByRole("button", { name: "Réessayer quand même" }));

    await waitFor(() => expect(resolve).toHaveBeenCalledWith("amb-1", "retry"));
  });

  it("abandons an uncertain job without a confirmation", async () => {
    const resolve = vi.fn().mockResolvedValue(makeJob({ state: "failed" }));
    mocks.commands.jobResolveAmbiguous = resolve;
    renderDrawer([makeJob({ id: "amb-1", state: "needs_attention" })]);

    await userEvent.click(screen.getByRole("button", { name: "Abandonner" }));

    await waitFor(() => expect(resolve).toHaveBeenCalledWith("amb-1", "abandon"));
  });
});
