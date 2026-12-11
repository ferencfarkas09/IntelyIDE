import { Show } from "solid-js";
import { t } from "../../i18n";
import { ChoiceCard } from "../../ui-kit";
import { computerEnabled } from "./toggle";

/** What New run asks for ("Let this run use"): memory only, default off, never remembered. */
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

/** The request fields: only what was switched on, so a plain run is byte-identical to before. */
export const computerRequest = (p: ComputerPick): { computer?: { chrome: boolean; terminal: boolean } } =>
  p.chrome || p.terminal ? { computer: { chrome: p.chrome === true, terminal: p.terminal === true } } : {};
