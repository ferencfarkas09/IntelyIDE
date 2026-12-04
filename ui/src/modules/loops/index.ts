// Loops: ordered steps (agents, scripts, a person's approval, a delivery) that run in order and always end at a person's decision.
// This module owns the toggle (off by default) and, behind it, the Loops tool window. The window is added by `activate()`.
import { createEffect, createRoot, lazy } from "solid-js";
import { t } from "../../i18n";
import { registerSettingsSection } from "../../platform/settings";
import { ListChecks } from "../../ui-kit";
import { loopsEnabled } from "./toggle";

let live: (() => void)[] = [];

function activate(): void {
  if (live.length) return;
  // The tool window (step-list editor, run view, history, delivery) arrives with the next change; nothing is registered yet.
  live = [() => {}];
}

function deactivate(): void {
  for (const off of live) off();
  live = [];
}

export function register(): void {
  registerSettingsSection({ id: "loops", get title() { return t("loops.section.name"); }, order: 113, icon: ListChecks, searchTerms: ["loop", "loops", "agent", "workflow", "steps", "deliver", "review"], component: lazy(() => import("./LoopsSection")) });
  createRoot(() => createEffect(() => (loopsEnabled() ? activate() : deactivate())));
}
