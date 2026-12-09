// The backup reminder (1.4.1): once the store holds changes a remote lacks
// and has stayed unchanged a few seconds (a burst of changes counts once), an
// info toast offers Back up now, with View changes and Dismiss for today in
// its menu. × quiets it until the app restarts; a toast that times out comes
// back with the next change. Changes other machines pushed are not reminded
// of: that waits for multi-device sync.

import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { storeQueryKeys } from "@/app/apply/changeNotice";
import { AppSelect } from "@/app/components/AppSelect";
import { useNotifications } from "@/app/components/notifications";
import { useEventCallback } from "@/app/components/useEventCallback";
import { SemanticDiff } from "@/app/routes/history/CommitDetailPanel";
import { SettingsDialog } from "@/app/routes/settings/SettingsDialog";
import { usePushRemotes } from "@/app/routes/settings/versioning/usePushRemotes";
import { t } from "@/i18n/en";
import { unwrap, useTransport } from "@/ipc/transport";

/** How long the store stays unchanged before the reminder shows. */
export const REMINDER_DELAY_MS = 5_000;
/** A reminder shown this recently may still be on screen (12 s and its exit): the next one waits. */
const REMINDER_GAP_MS = 13_000;
/** ×: quiet until the app restarts. */
export const CLOSED_SESSION_KEY = "surjection.backupReminder.closed";
/** Dismiss for today: the local date it was chosen on. */
export const DISMISSED_DAY_KEY = "surjection.backupReminder.dismissedOn";

function localDay(now = new Date()): string {
  return `${now.getFullYear()}-${now.getMonth() + 1}-${now.getDate()}`;
}

export function BackupReminder() {
  const { commands } = useTransport();
  const { notify } = useNotifications();
  const push = usePushRemotes();
  const overview = useQuery({
    queryKey: storeQueryKeys.remotes,
    queryFn: async () => unwrap(await commands.remotesOverview()),
    // Commits made outside the app (the CLI) show up on the next focus.
    refetchOnWindowFocus: true,
    staleTime: 60_000,
  });
  const behind = (overview.data?.remotes ?? []).filter((remote) => (remote.status.ahead ?? 0) > 0);
  // Changes with every new commit, so the next change reminds again.
  const key = behind.map((remote) => `${remote.name}:${remote.status.ahead}`).join("|");
  const shownKey = useRef("");
  const shownAt = useRef(Number.NEGATIVE_INFINITY);
  const [viewing, setViewing] = useState<string[] | null>(null);

  const remind = useEventCallback(() => {
    if (sessionStorage.getItem(CLOSED_SESSION_KEY) !== null || localStorage.getItem(DISMISSED_DAY_KEY) === localDay()) {
      return;
    }
    const names = behind.map((remote) => remote.name);
    shownKey.current = key;
    shownAt.current = Date.now();
    notify({
      tone: "info",
      message: t("settings.versioning.reminder.message", { remotes: names.join(", ") }),
      actionLabel: t("settings.versioning.reminder.push"),
      // Several remotes behind: Push all, as Settings does.
      onAction: () => push.mutate(names.length === 1 ? names[0] : null),
      menu: {
        label: t("settings.versioning.reminder.more"),
        items: [
          { label: t("settings.versioning.reminder.view"), onAction: () => setViewing(names) },
          {
            label: t("settings.versioning.reminder.today"),
            onAction: () => localStorage.setItem(DISMISSED_DAY_KEY, localDay()),
          },
        ],
      },
      onClose: () => sessionStorage.setItem(CLOSED_SESSION_KEY, "1"),
    });
  });

  useEffect(() => {
    if (key === "") {
      shownKey.current = "";
      return undefined;
    }
    if (key === shownKey.current) {
      return undefined;
    }
    const timer = window.setTimeout(remind, Math.max(REMINDER_DELAY_MS, shownAt.current + REMINDER_GAP_MS - Date.now()));
    return () => window.clearTimeout(timer);
  }, [key, remind]);

  return viewing ? <UnpushedChangesDialog remotes={viewing} onClose={() => setViewing(null)} /> : null;
}

function UnpushedChangesDialog({ remotes, onClose }: { remotes: string[]; onClose: () => void }) {
  const { commands } = useTransport();
  const push = usePushRemotes();
  const [remote, setRemote] = useState(remotes[0]);
  const unpushed = useQuery({
    queryKey: [...storeQueryKeys.unpushed, remote],
    queryFn: async () => unwrap(await commands.unpushedChanges(remote)),
  });
  const changes = unpushed.data?.changes;

  return (
    <SettingsDialog
      title={t("settings.versioning.unpushed.title")}
      subtitle={remote}
      closeLabel={t("settings.versioning.close")}
      onClose={onClose}
      wide
      initialFocus="dialog"
      actions={
        <>
          <button className="secondary-button secondary-button--compact" type="button" onClick={onClose}>
            {t("settings.versioning.close")}
          </button>
          <button
            className="primary-button primary-button--compact"
            type="button"
            disabled={push.isPending || !changes || changes.length === 0}
            onClick={() =>
              push.mutate(remote, {
                onSuccess: (entries) => {
                  if (entries.every((entry) => entry.ok)) {
                    onClose();
                  }
                },
              })
            }
          >
            {t("settings.versioning.reminder.push")}
          </button>
        </>
      }
    >
      {remotes.length > 1 ? (
        <AppSelect
          value={remote}
          options={remotes.map((name) => ({ value: name, label: name }))}
          onChange={setRemote}
          ariaLabel={t("settings.versioning.unpushed.remote")}
        />
      ) : null}
      <p className="project-dialog__hint">{t("settings.versioning.unpushed.intro", { remote })}</p>
      {unpushed.isPending ? <p className="project-dialog__hint">{t("settings.versioning.unpushed.loading")}</p> : null}
      {changes ? (
        changes.length > 0 ? (
          <SemanticDiff changes={changes} />
        ) : (
          <p>{t("settings.versioning.unpushed.none", { remote })}</p>
        )
      ) : null}
    </SettingsDialog>
  );
}
