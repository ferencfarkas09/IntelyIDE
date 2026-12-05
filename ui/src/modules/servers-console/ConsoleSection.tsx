import { onMount } from "solid-js";
import { t } from "../../i18n";
import { FormGroup, FormRow, Switch } from "../../ui-kit";
import { serversConsoleEnabled, setServersConsoleEnabled, syncServersConsoleEnabled } from "./toggle";

/** Settings section: the toggle that shows the Servers console in the rail and its card on the Dashboard. */
export default function ConsoleSection() {
  onMount(() => void syncServersConsoleEnabled());
  return (
    <FormGroup title={t("srvc.section.title")} description={t("srvc.section.desc")}>
      <FormRow label={t("srvc.section.enable")} description={t("srvc.section.enableDesc")}>
        <Switch checked={serversConsoleEnabled()} onChange={setServersConsoleEnabled} aria-label={t("srvc.section.enableAria")} />
      </FormRow>
    </FormGroup>
  );
}
