// "Let this run use my Chrome / my Terminal" (docs/design-use-my-computer.md): the Settings page and the extras toggle `computer.use`
// (default OFF). The per-run switches live in New run and on the run header; the rules live in Rust (`policy::computer`).
import { lazy } from "solid-js";
import { t } from "../../i18n";
import { registerSettingsSection } from "../../platform/settings";
import { Monitor } from "../../ui-kit/icons";

export function register(): void {
  registerSettingsSection({ id: "computer", get title() { return t("computer.section.name"); }, order: 114, icon: Monitor, searchTerms: ["computer use", "chrome", "browser", "terminal", "agent terminal", "számítógép", "böngésző"], component: lazy(() => import("./ComputerSection")) });
}
