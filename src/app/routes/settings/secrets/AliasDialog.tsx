// Settings > Secrets, "Add alias…" and each row's "Change…" (#56): point an alias at the OS
// keyring (a value typed once into a masked field), a 1Password item or an environment variable,
// for every machine or this machine only. Moving off the keyring can delete the old keyring entry
// on this machine; the backend does that after the new reference is saved, so a failed change never
// costs the value. Values go one way: nothing here ever receives one back.

import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useId, useState } from "react";
import { storeQueryKeys, useChangeNotice } from "@/app/apply/changeNotice";
import { useNotifications } from "@/app/components/notifications";
import { failureText } from "@/app/routes/projects/labels";
import { SettingsDialog } from "@/app/routes/settings/SettingsDialog";
import {
  FIX_INPUT_KEYS,
  FIX_KEYS,
  FIX_KINDS,
  SECRET_ALIAS,
  fixReference,
  fixValueValid,
  type FixKind,
} from "@/app/routes/settings/secrets/labels";
import { t } from "@/i18n/en";
import type { AliasEntry, ChangeResult, SecretScope } from "@/ipc/bindings";
import { unwrap, useTransport } from "@/ipc/transport";

export type AliasDialogProps =
  | {
      mode: "add";
      /** Aliases already defined: adding one of them is refused (Change… edits it). */
      taken: readonly string[];
      /** A name to start from, e.g. an alias servers use that no catalog defines. */
      initialName?: string;
      onClose: () => void;
    }
  | { mode: "change"; alias: AliasEntry; onClose: () => void };

/** The form and text a current reference starts the dialog with; a keyring value is never shown. */
function startFrom(reference: string | null): { kind: FixKind | null; text: string } {
  if (reference === null) return { kind: null, text: "" };
  if (reference.startsWith("keyring://")) return { kind: "keyring", text: "" };
  if (reference.startsWith("env:")) return { kind: "env", text: reference.slice("env:".length) };
  if (reference.startsWith("op://")) return { kind: "op", text: reference };
  return { kind: null, text: "" };
}

export function AliasDialog(props: AliasDialogProps) {
  const { onClose } = props;
  const current = props.mode === "change" ? props.alias : null;
  const { commands } = useTransport();
  const { notify } = useNotifications();
  const reportChange = useChangeNotice();
  const queryClient = useQueryClient();
  const formId = useId();
  const start = startFrom(current?.reference ?? null);
  const [name, setName] = useState(props.mode === "add" ? (props.initialName ?? "") : "");
  const [kind, setKind] = useState<FixKind | null>(start.kind);
  const [text, setText] = useState(start.text);
  const [thisMachine, setThisMachine] = useState(current?.source === "machine");
  const [clearKeyring, setClearKeyring] = useState(false);

  const alias = current ? current.alias : name.trim();
  const scope: SecretScope = thisMachine ? "this_machine" : "store";
  const value = kind === "keyring" ? text : text.trim();
  const nameProblem =
    props.mode !== "add" || alias === ""
      ? null
      : !SECRET_ALIAS.test(alias)
        ? t("settings.secrets.alias.badName")
        : props.taken.includes(alias)
          ? t("settings.secrets.alias.taken", { alias })
          : null;
  // This machine stops using its keyring entry only when the reference in force here changes:
  // a shared change under this machine's own reference leaves it in use.
  const offersClear =
    current !== null &&
    current.reference.startsWith("keyring://") &&
    kind !== null &&
    kind !== "keyring" &&
    (thisMachine || current.source === "store");
  const unchanged =
    current !== null &&
    kind !== null &&
    kind !== "keyring" &&
    fixReference(kind, value) === current.reference &&
    thisMachine === (current.source === "machine");
  const ready = alias !== "" && nameProblem === null && kind !== null && fixValueValid(kind, value) && !unchanged;

  const save = useMutation({
    mutationFn: async ({ sent, chosen }: { sent: string; chosen: FixKind }) => {
      if (chosen === "keyring") {
        return { change: unwrap(await commands.setSecretKeyringValue(alias, sent, scope)), keyringCleared: null };
      }
      return unwrap(
        await commands.changeSecretReference(alias, fixReference(chosen, sent), scope, offersClear && clearKeyring),
      );
    },
  });

  async function submit() {
    if (!ready || kind === null || save.isPending) {
      return;
    }
    // A keyring value leaves the form before it is sent.
    const sent = value;
    if (kind === "keyring") {
      setText("");
    }
    let result: { change: ChangeResult; keyringCleared?: string | null };
    try {
      result = await save.mutateAsync({ sent, chosen: kind });
    } catch (error) {
      notify({ tone: "error", message: failureText(error) });
      return;
    }
    reportChange(
      result.change,
      props.mode === "add"
        ? t("settings.secrets.alias.added", { alias })
        : result.keyringCleared
          ? t("settings.secrets.alias.changedCleared", { alias })
          : t("settings.secrets.alias.changed", { alias }),
    );
    void queryClient.invalidateQueries({ queryKey: storeQueryKeys.secrets });
    onClose();
  }

  const title =
    props.mode === "add" ? t("settings.secrets.alias.addTitle") : t("settings.secrets.alias.changeTitle", { alias });
  return (
    <SettingsDialog
      title={title}
      closeLabel={t("settings.secrets.cancel")}
      onClose={onClose}
      dismissible={!save.isPending}
      actions={
        <>
          <button className="secondary-button secondary-button--compact" type="button" onClick={onClose}>
            {t("settings.secrets.cancel")}
          </button>
          <button
            className="primary-button primary-button--compact"
            type="submit"
            form={formId}
            disabled={!ready || save.isPending}
          >
            {props.mode === "add" ? t("settings.secrets.alias.addSubmit") : t("settings.secrets.save")}
          </button>
        </>
      }
    >
      <form
        id={formId}
        className="secrets-alias-form"
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        {props.mode === "add" ? (
          <>
            <label className="project-dialog__field">
              <span>{t("settings.secrets.alias.name")}</span>
              <input
                className="tool-manage-dialog__search"
                type="text"
                spellCheck={false}
                autoComplete="off"
                value={name}
                onChange={(event) => setName(event.target.value)}
              />
            </label>
            {nameProblem ? (
              <span className="project-dialog__hint" role="alert">
                {nameProblem}
              </span>
            ) : (
              <span className="project-dialog__hint">{t("settings.secrets.alias.nameHint")}</span>
            )}
          </>
        ) : (
          <p className="secrets-alias-form__current">
            {t("settings.secrets.alias.current")} <code>{current?.reference}</code>
          </p>
        )}
        <fieldset className="secrets-alias-form__kinds">
          <legend>{t("settings.secrets.alias.where")}</legend>
          {FIX_KINDS.map((option) => (
            <label key={option} className="project-dialog__choice">
              <input
                type="radio"
                name={`${formId}-kind`}
                checked={kind === option}
                onChange={() => {
                  setKind(option);
                  const restart = startFrom(current?.reference ?? null);
                  setText(restart.kind === option ? restart.text : "");
                }}
              />
              <span>{t(FIX_KEYS[option])}</span>
            </label>
          ))}
        </fieldset>
        {kind ? (
          <label className="project-dialog__field">
            <span>{t(FIX_INPUT_KEYS[kind])}</span>
            <input
              className="tool-manage-dialog__search"
              type={kind === "keyring" ? "password" : "text"}
              autoComplete="off"
              spellCheck={false}
              placeholder={kind === "op" ? t("settings.secrets.fix.opPlaceholder") : undefined}
              value={text}
              onChange={(event) => setText(event.target.value)}
            />
          </label>
        ) : null}
        {kind === "keyring" ? (
          <span className="project-dialog__hint">
            {current?.reference === `keyring://surjection/${alias}`
              ? t("settings.secrets.alias.keyringReplaceHint")
              : t("settings.secrets.alias.keyringHint", { alias: alias || "ALIAS" })}
          </span>
        ) : null}
        <label className="project-dialog__choice">
          <input type="checkbox" checked={thisMachine} onChange={(event) => setThisMachine(event.target.checked)} />
          <span>{t("settings.secrets.fix.thisMachine")}</span>
        </label>
        {current?.source === "machine" && !thisMachine ? (
          <span className="project-dialog__hint" role="note">
            {t("settings.secrets.alias.sharedHint", { reference: current.reference })}
          </span>
        ) : null}
        {offersClear ? (
          <label className="project-dialog__choice">
            <input type="checkbox" checked={clearKeyring} onChange={(event) => setClearKeyring(event.target.checked)} />
            <span>
              <span>{t("settings.secrets.alias.clearKeyring")}</span>
              <span className="project-dialog__hint">{t("settings.secrets.alias.clearKeyringHint")}</span>
            </span>
          </label>
        ) : null}
        {current?.userVariable ? (
          <span className="project-dialog__hint" role="note">
            {t("settings.secrets.alias.userVariableHint", { name: current.userVariable })}
          </span>
        ) : null}
      </form>
    </SettingsDialog>
  );
}
