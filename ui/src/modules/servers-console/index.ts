// Servers console: a tool window (rail) with every machine you added, its CPU, memory and disk over the last half hour, the agent files it
// runs, and the two actions that change a server (update the agent files, uninstall them). A lazy extra, switched off until the person turns it
// on in Settings (extras key `servers.console`): it reads the machines it shows over ssh, read-only, while a card is on screen.
import { createEffect, createRoot, lazy } from "solid-js";
import { t } from "../../i18n";
import { registerCommand } from "../../platform/commands";
import { activateRailItem, getRailItem, registerRailItem } from "../../platform/rail";
import { registerSettingsSection } from "../../platform/settings";
import { registerWidget } from "../../platform/widgets";
import { Server } from "../../ui-kit";
import { serversConsoleEnabled } from "./toggle";

let live: (() => void)[] = [];

function activate(): void {
  if (live.length) return;
  live = [
    registerRailItem({ id: "servers", icon: Server, get title() { return t("srvc.name"); }, order: 78, position: "left", panel: lazy(() => import("./ConsolePanel")) }),
    registerCommand({ id: "servers.console.open", get title() { return t("srvc.cmd.open"); }, get group() { return t("srvc.name"); }, keywords: ["servers", "ssh", "remote", "health", "cpu", "memory", "disk", "update", "uninstall", "machines"], run: () => { const item = getRailItem("servers"); if (item) activateRailItem(item); } }),
    registerWidget({ id: "servers-health", get title() { return t("srvc.widget.title"); }, get description() { return t("srvc.widget.desc"); }, icon: Server, category: "servers", order: 55, defaultSize: "m", when: serversConsoleEnabled, component: lazy(() => import("./HealthWidget")) }),
  ];
}

function deactivate(): void {
  for (const off of live) off();
  live = [];
}

export function register(): void {
  registerSettingsSection({ id: "servers-console", get title() { return t("srvc.section.name"); }, order: 52, icon: Server, searchTerms: ["servers", "console", "health", "cpu", "memory", "disk", "update", "uninstall", "ssh"], component: lazy(() => import("./ConsoleSection")) });
  createRoot(() => createEffect(() => (serversConsoleEnabled() ? activate() : deactivate())));
}
