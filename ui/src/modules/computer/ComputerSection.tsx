import { createSignal, For, onMount, Show } from "solid-js";
import { t } from "../../i18n";
import { Button, FormGroup, FormRow, IconButton, Input, Switch } from "../../ui-kit";
import { X } from "../../ui-kit/icons";
import { addSensitiveHost, computerEnabled, removeSensitiveHost, sensitiveHosts, setComputerEnabled, syncComputer } from "./toggle";

/** Settings > Computer use: the extras toggle, what each surface is, the sites that always ask (the person may add, never shorten), the gap. */
export default function ComputerSection() {
  onMount(() => void syncComputer());
  const [draft, setDraft] = createSignal("");
  const [bad, setBad] = createSignal(false);
  const add = () => {
    const ok = addSensitiveHost(draft());
    setBad(!ok);
    if (ok) setDraft("");
  };
  return (
    <>
      <FormGroup title={t("computer.section.name")} description={t("computer.section.intro")}>
        <FormRow label={t("computer.toggle.label")} description={t("computer.toggle.desc")}>
          <Switch checked={computerEnabled()} onChange={setComputerEnabled} aria-label={t("computer.toggle.label")} data-testid="computer-toggle" />
        </FormRow>
        <FormRow label={t("computer.chrome.title")} description={t("computer.chrome.desc")}>{null}</FormRow>
        <FormRow label={t("computer.terminal.title")} description={t("computer.terminal.desc")}>{null}</FormRow>
        <FormRow label={t("computer.screen.title")} description={t("computer.screen.gap")}>{null}</FormRow>
        <p class="settings__note" data-testid="computer-privacy">{t("computer.privacy")}</p>
      </FormGroup>
      <Show when={computerEnabled()}>
        <FormGroup title={t("computer.sensitive.title")} description={t("computer.sensitive.desc")}>
          <FormRow label={t("computer.sensitive.add")}>
            <Input value={draft()} onInput={(e) => (setDraft(e.currentTarget.value), setBad(false))} placeholder={t("computer.sensitive.placeholder")} aria-label={t("computer.sensitive.title")} data-testid="computer-host-input" onKeyDown={(e: KeyboardEvent) => e.key === "Enter" && add()} />
            <Button size="sm" onClick={add} data-testid="computer-host-add">{t("computer.sensitive.add")}</Button>
          </FormRow>
          <Show when={bad()}>
            <p class="settings__note" role="alert">{t("computer.sensitive.invalid")}</p>
          </Show>
          <ul class="computer-hosts" data-testid="computer-hosts">
            <For each={sensitiveHosts()}>
              {(h) => (
                <li>
                  <span class="ui-mono">{h}</span>
                  <IconButton icon={X} size="sm" variant="ghost" label={t("computer.sensitive.remove", { host: h })} tooltip={t("computer.sensitive.remove", { host: h })} onClick={() => removeSensitiveHost(h)} />
                </li>
              )}
            </For>
          </ul>
        </FormGroup>
        <FormGroup title={t("computer.never.title")} description={t("computer.never.desc")}>{null}</FormGroup>
      </Show>
    </>
  );
}
