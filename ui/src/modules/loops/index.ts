// Loops: ordered steps (agents, scripts, a person's approval, a delivery) that run in order and always end at a person's decision.
// Switched on in Settings > Loops (off by default). Behind the switch: the Loops tool window and its command. The backend is
// `crates/loops` and `crates/loops_host` (docs/loops.md).
import { createEffect, createRoot, lazy } from "solid-js";
import { t } from "../../i18n";
import { registerCommand } from "../../platform/commands";
import { registerSettingsSection } from "../../platform/settings";
import { openTab, registerTabType } from "../../platform/tabs";
import { ListChecks } from "../../ui-kit";
import { inTauri } from "../l10n/api";
import { loopsEnabled } from "./toggle";

let live: (() => void)[] = [];

function openLoops(): void {
  void openTab({ type: "loops", id: "loops", title: t("loops.name") });
}

function activate(): void {
  if (live.length) return;
  live = [
    registerTabType({ type: "loops", get title() { return t("loops.name"); }, icon: ListChecks, component: lazy(() => import("./LoopsTab")), canClose: true }),
    registerCommand({ id: "loops.open", get title() { return t("loops.cmd.open"); }, get group() { return t("loops.name"); }, keywords: ["loop", "loops", "agent", "workflow", "steps", "review", "deliver", "run"], run: openLoops }),
  ];
  // A plain browser (`?loops=demo`, the screenshots) opens the window by itself; the app never does.
  if (!inTauri() && new URLSearchParams(globalThis.location?.search).has("loops")) queueMicrotask(openLoops);
}

function deactivate(): void {
  for (const off of live) off();
  live = [];
}

export function register(): void {
  registerSettingsSection({ id: "loops", get title() { return t("loops.section.name"); }, order: 113, icon: ListChecks, searchTerms: ["loop", "loops", "agent", "workflow", "steps", "deliver", "review"], component: lazy(() => import("./LoopsSection")) });
  createRoot(() => createEffect(() => (loopsEnabled() ? activate() : deactivate())));
}
