import { Show } from "solid-js";
import { t } from "../../i18n";
import { ChoiceCard } from "../../ui-kit";
import { computerEnabled } from "./toggle";

/**
 * What New run asks for ("Let this run use"). Default off. Chrome is offered as it was at the last start with the same repositories (see
 * `chromeRemembered`); the terminal is never remembered.
 */
export type ComputerPick = { chrome?: boolean; terminal?: boolean };

/** The two switches of the New run dialog. Shown only when Settings > Computer use is on and the run is a local Claude run. */
export function ComputerSwitches(props: { value: ComputerPick; onChange: (next: ComputerPick) => void; offered: boolean; bypass: boolean; disabled?: boolean }) {
  return (
    <Show when={computerEnabled() && props.offered}>
      <fieldset class="computer-switches" data-testid="computer-switches">
        <legend>{t("computer.switch.title")}</legend>
        <ChoiceCard type="switch" checked={props.value.chrome === true} onChange={(on) => props.onChange({ ...props.value, chrome: on || undefined })} title={t("computer.switch.chrome")} description={t("computer.chrome.desc")} disabled={props.disabled} />
        <ChoiceCard type="switch" checked={props.value.terminal === true} onChange={(on) => props.onChange({ ...props.value, terminal: on || undefined })} title={t("computer.switch.terminal")} description={t("computer.terminal.desc")} disabled={props.disabled} />
        <Show when={props.bypass && (props.value.chrome || props.value.terminal)}>
          <p class="computer-switches__warn" role="alert" data-testid="computer-bypass-warning">{t("computer.switch.warnBypass")}</p>
        </Show>
      </fieldset>
    </Show>
  );
}

/** Whether the last run started with these repositories used Chrome: on only when that holds for every one of them. */
export const chromeRemembered = (saved: unknown, repoIds: readonly string[]): boolean =>
  repoIds.length > 0 && Array.isArray(saved) && repoIds.every((id) => saved.includes(id));

/** `runs.chromeRepos` after a start: the repositories of the run are added or taken out, the others stay. */
export const rememberChrome = (saved: unknown, repoIds: readonly string[], on: boolean): string[] => {
  const rest = (Array.isArray(saved) ? saved : []).filter((id): id is string => typeof id === "string" && !repoIds.includes(id));
  return on ? [...rest, ...repoIds].slice(-200) : rest;
};

/** The request fields: only what was switched on, so a plain run is byte-identical to before. */
export const computerRequest = (p: ComputerPick): { computer?: { chrome: boolean; terminal: boolean } } =>
  p.chrome || p.terminal ? { computer: { chrome: p.chrome === true, terminal: p.terminal === true } } : {};
