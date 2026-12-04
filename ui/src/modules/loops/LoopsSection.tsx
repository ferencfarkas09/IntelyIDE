import { onMount } from "solid-js";
import { t } from "../../i18n";
import { FormGroup, FormRow, Switch } from "../../ui-kit";
import { loopsEnabled, setLoopsEnabled, syncLoopsEnabled } from "./toggle";

/** Settings section: the switch that turns Loops on. Off by default. */
export default function LoopsSection() {
  onMount(() => void syncLoopsEnabled());
  return (
    <FormGroup title={t("loops.section.title")} description={t("loops.section.desc")}>
      <FormRow label={t("loops.section.enable")} description={t("loops.section.enableDesc")}>
        <Switch checked={loopsEnabled()} onChange={setLoopsEnabled} aria-label={t("loops.section.enableAria")} />
      </FormRow>
    </FormGroup>
  );
}
