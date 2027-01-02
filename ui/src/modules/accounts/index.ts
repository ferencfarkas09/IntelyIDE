// Several Claude accounts on one computer: the list and the sign-in (Settings > Claude accounts), the choice in New run and the badge of a
// run. The bottom bar shows the plan of the account the open run works with. The logins are the claude CLI's own; see `agent_host::accounts`.
import { createEffect, createRoot, lazy } from "solid-js";
import { t } from "../../i18n";
import { registerSettingsSection } from "../../platform/settings";
import { agentRow, selectedAgentId } from "../../store/agents";
import { Users } from "../../ui-kit/icons";
import { setPlanAccount } from "../usage/store";

export function register(): void {
  registerSettingsSection({
    id: "accounts",
    get title() { return t("accounts.section.name"); },
    order: 40.5, // right after Providers (40); Agents has 41
    icon: Users,
    searchTerms: ["account", "accounts", "claude", "login", "sign in", "subscription", "work", "personal", "plan"],
    component: lazy(() => import("./AccountsSection")),
  });
  createRoot(() => createEffect(() => setPlanAccount(agentRow(selectedAgentId())?.account ?? undefined)));
}
