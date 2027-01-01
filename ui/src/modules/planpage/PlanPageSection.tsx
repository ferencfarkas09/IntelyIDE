import { onMount } from "solid-js";
import { t } from "../../i18n";
import { FormGroup, FormRow, SegmentedControl } from "../../ui-kit";
import { planPageEnabled, setPlanPageEnabled, syncPlanPageEnabled } from "./toggle";

/** Settings section: how a proposed plan is shown, as the page (default) or as the plain card. */
export default function PlanPageSection() {
  onMount(() => void syncPlanPageEnabled());
  return (
    <FormGroup title={t("planpage.section.title")} description={t("planpage.section.desc")}>
      <FormRow label={t("planpage.section.view")} description={t("planpage.section.viewDesc")}>
        <SegmentedControl
          size="sm"
          aria-label={t("planpage.section.aria")}
          value={planPageEnabled() ? "page" : "card"}
          onChange={(v) => setPlanPageEnabled(v === "page")}
          options={[
            { value: "page", label: t("planpage.section.page") },
            { value: "card", label: t("planpage.section.card") },
          ]}
        />
      </FormRow>
    </FormGroup>
  );
}
