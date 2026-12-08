import { t } from "../../i18n";
import { appMode, showTabInAgent } from "../../platform/mode";
import { openTab } from "../../platform/tabs";

/** The tab of one plan (one per ExitPlanMode request). In Agent mode it shows in the middle of the Agent workspace. */
export function openPlanPage(agentId: string, reqId: string): string {
  const id = openTab({ type: "planpage", id: `plan:${agentId}:${reqId}`, title: t("planpage.tab"), params: { agentId, reqId } });
  if (appMode() === "agent") showTabInAgent(id);
  return id;
}
