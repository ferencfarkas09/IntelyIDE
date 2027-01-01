// The plan page (Plan view: Page / Plain card). A tab type and a Settings section; the page code loads with the first plan that is
// opened. Everything is local: the page reads the run's own transcript, and its only outputs are the approval card's answers and
// a file the person exports.
import { lazy } from "solid-js";
import { t } from "../../i18n";
import { registerCommand } from "../../platform/commands";
import { registerSettingsSection } from "../../platform/settings";
import { registerTabType } from "../../platform/tabs";
import { agentView, selectedAgentId } from "../../store/agents";
import { FileText, ListChecks } from "../../ui-kit";
import { openPlanPage } from "./openers";
import { plansOf } from "./planDocs";
import { planPageEnabled } from "./toggle";

const latest = () => {
  const id = selectedAgentId();
  const plans = id ? plansOf(id, agentView(id)?.items ?? []).plans : [];
  return id && plans.length ? { id, reqId: plans[plans.length - 1].reqId } : undefined;
};

export function register(): void {
  registerTabType({ type: "planpage", get title() { return t("planpage.tab"); }, icon: ListChecks, canClose: true, component: lazy(() => import("./PlanPage")) });
  registerSettingsSection({ id: "planpage", get title() { return t("planpage.section.name"); }, order: 53, icon: FileText, searchTerms: ["plan", "terv", "outline", "checklist", "export", "page", "card"], component: lazy(() => import("./PlanPageSection")) });
  registerCommand({
    id: "planpage.open",
    get title() { return t("planpage.cmd.open"); },
    get group() { return t("group.agents"); },
    keywords: ["plan", "terv", "steps", "outline"],
    when: () => planPageEnabled() && !!latest(),
    run: () => {
      const l = latest();
      if (l) openPlanPage(l.id, l.reqId);
    },
  });
}
