import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { Dialog, toast } from "../../ui-kit";
import { readStored, writeStored } from "../../ui-kit/storage";
import { t, type MessageKey } from "../../i18n";
import { ipc } from "../../ipc";
import type { SdkCheck } from "../../ipc/sdk";
import { appVersion } from "../whatsnew/state";
import { SdkInstall } from "./SdkInstall";
import "./providers.css";

/** The version of the app the installed SDK was last found good for (the webview's own storage: one short string). */
export const SDK_OK_KEY = "intely.sdk.okFor";
/** The check hashes some thousand files: it waits until the window is up. */
export const SDK_CHECK_DELAY_MS = 8000;

/**
 * Looks at the Claude Agent SDK once per version of the app. `undefined` = nothing to say: already checked for this version, Claude is off or
 * its CLI is not there (its card says that), or the check could not be made (a run says why in full).
 */
export async function checkAfterUpdate(version: string | undefined): Promise<SdkCheck | undefined> {
  if (!version || readStored(SDK_OK_KEY) === version) return undefined;
  try {
    const claude = (await ipc.providers.list()).find((p) => p.id === "claude");
    if (!claude || claude.state === "off" || claude.state === "blocked" || claude.state === "notInstalled") return undefined;
    const found = await ipc.sdk.check();
    if (found.ok) writeStored(SDK_OK_KEY, version);
    return found.ok ? undefined : found;
  } catch {
    return undefined;
  }
}

/** Overlay: after an update that moved the pinned SDK, offers to install it before a run fails on it. Renders nothing until then. */
export default function SdkWatcher() {
  const [issue, setIssue] = createSignal<SdkCheck>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  onMount(() => {
    timer = setTimeout(() => {
      void appVersion().then(checkAfterUpdate).then((found) => {
        if (!found) return;
        toast.show({
          title: t("providers.sdk.watch.title"),
          description: t("providers.sdk.watch.desc"),
          tone: "warn",
          duration: 0,
          action: { label: t("providers.sdk.install.button"), onSelect: () => setIssue(found) },
        });
      });
    }, SDK_CHECK_DELAY_MS);
  });
  onCleanup(() => clearTimeout(timer));
  return (
    <Dialog open={!!issue()} onClose={() => setIssue(undefined)} size="sm" title={t("providers.sdk.watch.title")} description={t("providers.sdk.watch.desc")}>
      <Show when={issue()}>
        {(i) => (
          <>
            <Show when={i().code}>{(c) => <p class="sdkinstall__plan">{t(`providers.sdk.lead.${c()}` as MessageKey)}</p>}</Show>
            <SdkInstall onDone={() => void appVersion().then((v) => v && writeStored(SDK_OK_KEY, v))} />
          </>
        )}
      </Show>
    </Dialog>
  );
}
