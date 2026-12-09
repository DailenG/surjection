// Push to one remote or all of them, shared by Settings > Versioning &
// Backup and the backup reminder (1.4.1): a toast per failed remote, one for
// those pushed, then the status refetched.

import { useMutation, useQueryClient } from "@tanstack/react-query";
import { storeQueryKeys, useInvalidateStore } from "@/app/apply/changeNotice";
import { useNotifications } from "@/app/components/notifications";
import { failureText } from "@/app/routes/projects/labels";
import { failureOf } from "@/app/routes/settings/versioning/labels";
import { t } from "@/i18n/en";
import type { PushEntry } from "@/ipc/bindings";
import { unwrap, useTransport } from "@/ipc/transport";

export function usePushRemotes() {
  const { commands } = useTransport();
  const { notify } = useNotifications();
  const queryClient = useQueryClient();
  const invalidateStore = useInvalidateStore();
  const refreshRemotes = () =>
    Promise.all(
      [storeQueryKeys.remotes, storeQueryKeys.unpushed].map((queryKey) => queryClient.invalidateQueries({ queryKey })),
    );

  return useMutation({
    mutationFn: async (name: string | null) => unwrap(await commands.pushRemotes(name)),
    onSuccess: (entries: PushEntry[]) => {
      for (const entry of entries.filter((item) => !item.ok)) {
        notify({
          tone: "error",
          message: t("settings.versioning.push.failed", { remote: entry.remote, error: failureOf(entry.error) }),
        });
      }
      const pushed = entries.filter((item) => item.ok).map((item) => item.remote);
      if (pushed.length > 0) {
        notify({ tone: "success", message: t("settings.versioning.push.done", { remotes: pushed.join(", ") }) });
      }
      // A rejected git push pulled first, which changes the store.
      void (entries.some((item) => item.pulled) ? invalidateStore() : refreshRemotes());
    },
    onError: (error: unknown) => {
      notify({ tone: "error", message: failureText(error) });
      void refreshRemotes();
    },
  });
}
