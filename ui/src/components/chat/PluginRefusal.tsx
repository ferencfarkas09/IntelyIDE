import { createContext, createSignal, Show, useContext } from "solid-js";
import { agentRow } from "../../store/agents";
import type { ToolItem } from "../../store/agent-reducer";
import { t } from "../../i18n";
import { Button, Copy, Icon, ShieldAlert, SquareTerminal, toast } from "../../ui-kit";
import { pluginRefusalOf } from "./refusal";

/** The run whose transcript is drawn; absent in a shared, read-only transcript, where nothing can be run. */
export const TranscriptRun = createContext<() => string | undefined>(() => undefined);

const commandIn = (item: ToolItem): string | undefined => {
  const c = item.toolKind === "exec" && item.input && typeof item.input === "object" ? (item.input as { command?: unknown }).command : undefined;
  return typeof c === "string" && c.trim() ? c : undefined;
};

async function copy(command: string, done: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(command);
    toast.show({ title: done, tone: "ok", duration: 5000 });
  } catch {
    toast.error(t("chat.plugin.copyFailed"));
  }
}

/**
 * A call that a plugin inside the Claude CLI refused (`cc-plugin-privacy`): who said no, and the way on. The IDE cannot lift it, for one call or
 * for the session, so the only button is the person's own: the command is put at the prompt of a terminal, and runs when they press Enter.
 */
export function PluginRefusalNote(props: { item: ToolItem }) {
  const run = useContext(TranscriptRun);
  const [busy, setBusy] = createSignal(false);
  const refusal = () => (props.item.status === "denied" ? pluginRefusalOf(props.item.output) : undefined);
  const here = () => {
    const id = run();
    const row = id ? agentRow(id) : undefined;
    return row && !row.location ? row : undefined;
  };
  const runIt = async (command: string) => {
    if (busy()) return;
    setBusy(true);
    try {
      const { prefillTerminal } = await import("../../modules/terminal/store");
      if ((await prefillTerminal({ repoId: here()?.repoIds[0] }, command)) === "paste") await copy(command, t("chat.plugin.pasteHint"));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Show when={refusal()}>
      {(r) => (
        <div class="plugin-refusal" role="note" data-testid="plugin-refusal">
          <p class="plugin-refusal__title">
            <Icon icon={ShieldAlert} size={14} /> {t("chat.plugin.title", { plugin: r().plugin })}
          </p>
          <p class="plugin-refusal__text">{t("chat.plugin.desc")}</p>
          <Show when={here() && commandIn(props.item)}>
            {(c) => (
              <div class="plugin-refusal__actions">
                <Button size="sm" variant="secondary" icon={SquareTerminal} loading={busy()} title={t("chat.plugin.runTip")} onClick={() => void runIt(c())}>
                  {t("chat.plugin.run")}
                </Button>
                <Button size="sm" variant="ghost" icon={Copy} onClick={() => void copy(c(), t("chat.plugin.copied"))}>
                  {t("activity.copyCommand")}
                </Button>
              </div>
            )}
          </Show>
        </div>
      )}
    </Show>
  );
}
