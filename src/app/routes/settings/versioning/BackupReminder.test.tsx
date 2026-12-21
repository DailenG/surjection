// The backup reminder (1.5.0): when it shows, what each choice does, and
// when it stays quiet.

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { storeQueryKeys } from "@/app/apply/changeNotice";
import {
  BackupReminder,
  CLOSED_SESSION_KEY,
  DISMISSED_DAY_KEY,
  REMINDER_DELAY_MS,
} from "@/app/routes/settings/versioning/BackupReminder";
import { t } from "@/i18n/en";
import type { RemoteEntry, UnpushedChanges } from "@/ipc/bindings";
import { MOCK_REMOTES, ok } from "@/test/mockTransport";
import { renderWithProviders } from "@/test/renderWithProviders";

const MESSAGE = t("settings.versioning.reminder.message", { remotes: "Agent-Loadout" });
/**
 * Local noon: the tests advance the clock under a minute, which must not cross a
 * local midnight ("Dismiss for today" ends there), whatever the wall clock
 * or time zone the run starts in.
 */
const NOON = new Date(2026, 5, 15, 12, 0, 0);

function remote(ahead: number): RemoteEntry {
  return {
    name: "Agent-Loadout",
    kind: "folder",
    location: "C:/Syncs/Resilio/Code/Agent-Loadout",
    mode: "repo_per_machine",
    auth: null,
    username: null,
    push: "on-commit",
    pull: "manual",
    tokenStored: null,
    syncTool: "resilio",
    status: { reachable: true, pushedAt: null, pulledAt: null, ahead, behind: 0, lastError: null },
  };
}

const UNPUSHED: UnpushedChanges = {
  remote: "Agent-Loadout",
  ahead: 1,
  changes: [
    {
      entity: "skill/obsidian-canvas-creator",
      file: "skills/obsidian-canvas-creator/SKILL.md",
      change: "added",
      fields: [],
      text: null,
    },
  ],
};

async function renderReminder(initialAhead: number) {
  let ahead = initialAhead;
  const pushRemotes = vi.fn(async (name: string | null) => {
    ahead = 0;
    return ok([{ remote: name ?? "Agent-Loadout", ok: true, head: "abc1234", pulled: false, error: null }]);
  });
  const unpushedChanges = vi.fn(async () => ok(UNPUSHED));
  const view = renderWithProviders(<BackupReminder />, {
    commands: {
      remotesOverview: async () => ok({ ...MOCK_REMOTES, remotes: [remote(ahead)] }),
      pushRemotes,
      unpushedChanges,
    },
  });
  /** Another commit lands: the store change refetches the remotes. */
  const change = async () => {
    ahead += 1;
    await act(async () => {
      await view.queryClient.invalidateQueries({ queryKey: storeQueryKeys.remotes });
    });
    await settle();
  };
  // The reminder's delay starts once the remotes are read.
  await waitFor(() => expect(view.queryClient.getQueryData(storeQueryKeys.remotes)).toBeDefined());
  await settle();
  return { ...view, pushRemotes, unpushedChanges, change };
}

/**
 * Delivers the query's new data (TanStack notifies on a zero timer) and lets
 * the reminder's effect start its delay before the clock moves on: inside a
 * longer `act`, the effect would only run once that `act` ends.
 */
async function settle() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
}

async function waitOutDelay() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(REMINDER_DELAY_MS + 100);
  });
}

/** Past the action toast's 12 s, its exit animation and the gap before the next reminder. */
async function waitOutToast() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(14_000);
  });
}

function toast() {
  return screen.getByText(MESSAGE).closest(".app-notification") as HTMLElement;
}

describe("BackupReminder", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true, now: NOON });
    sessionStorage.clear();
    localStorage.clear();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("waits for the store to settle, then backs up now", async () => {
    const { pushRemotes } = await renderReminder(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(REMINDER_DELAY_MS - 1_000);
    });
    expect(screen.queryByText(MESSAGE)).toBeNull();
    await waitOutDelay();
    fireEvent.click(within(toast()).getByRole("button", { name: t("settings.versioning.reminder.push") }));
    await waitFor(() => expect(pushRemotes).toHaveBeenCalledWith("Agent-Loadout"));
    expect(await screen.findByText(t("settings.versioning.push.done", { remotes: "Agent-Loadout" }))).toBeInTheDocument();
  });

  it("stays quiet while every remote has every change", async () => {
    await renderReminder(0);
    await waitOutDelay();
    expect(screen.queryByText(MESSAGE)).toBeNull();
  });

  it("comes back with the next change after timing out", async () => {
    const { change } = await renderReminder(1);
    await waitOutDelay();
    expect(screen.getByText(MESSAGE)).toBeInTheDocument();
    await waitOutToast();
    expect(screen.queryByText(MESSAGE)).toBeNull();
    await change();
    await waitOutDelay();
    expect(screen.getByText(MESSAGE)).toBeInTheDocument();
  });

  it("closed with ×, stays quiet for the rest of the session", async () => {
    const { change } = await renderReminder(1);
    await waitOutDelay();
    fireEvent.click(within(toast()).getByRole("button", { name: t("notifications.close") }));
    expect(sessionStorage.getItem(CLOSED_SESSION_KEY)).not.toBeNull();
    await waitOutToast();
    await change();
    await waitOutDelay();
    expect(screen.queryByText(MESSAGE)).toBeNull();
  });

  it("dismissed for today, stays quiet until tomorrow", async () => {
    const { change } = await renderReminder(1);
    await waitOutDelay();
    fireEvent.click(within(toast()).getByRole("button", { name: t("settings.versioning.reminder.more") }));
    fireEvent.click(screen.getByRole("button", { name: t("settings.versioning.reminder.today") }));
    expect(localStorage.getItem(DISMISSED_DAY_KEY)).not.toBeNull();
    await waitOutToast();
    await change();
    await waitOutDelay();
    expect(screen.queryByText(MESSAGE)).toBeNull();

    // Just past local midnight, the next change reminds again.
    vi.setSystemTime(new Date(2026, 5, 16, 0, 0, 1));
    await change();
    await waitOutDelay();
    expect(screen.getByText(MESSAGE)).toBeInTheDocument();
  });

  it("shows what a push would bring and backs it up from there", async () => {
    const { pushRemotes, unpushedChanges } = await renderReminder(1);
    await waitOutDelay();
    const more = within(toast()).getByRole("button", { name: t("settings.versioning.reminder.more") });
    fireEvent.click(more);
    expect(more).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(screen.getByRole("button", { name: t("settings.versioning.reminder.view") }));
    const dialog = await screen.findByRole("dialog", { name: t("settings.versioning.unpushed.title") });
    expect(await within(dialog).findByText("skill/obsidian-canvas-creator")).toBeInTheDocument();
    expect(unpushedChanges).toHaveBeenCalledWith("Agent-Loadout");
    fireEvent.click(within(dialog).getByRole("button", { name: t("settings.versioning.reminder.push") }));
    await waitFor(() => expect(pushRemotes).toHaveBeenCalledWith("Agent-Loadout"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });
});
