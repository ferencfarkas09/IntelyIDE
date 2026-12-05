import { createResource, For, Show, type JSX } from "solid-js";
import { t } from "../../i18n";
import { Button, Dialog, FileJson, Icon, ListChecks, Plus } from "../../ui-kit";
import type { LucideIcon } from "lucide-solid";
import { loopsApi } from "./api";
import { MODE_CHOICES } from "./logic";
import { TEMPLATES } from "./templates";
import type { LoopDef } from "./types";

function Choice(props: { title: string; description: string; icon: LucideIcon; onClick: () => void; children?: JSX.Element; label?: string }) {
  return (
    <button type="button" class="loops-choice" aria-label={props.label} onClick={props.onClick}>
      <Icon icon={props.icon} size={20} />
      <span class="loops-choice__title">{props.title}</span>
      <span class="loops-choice__desc">{props.description}</span>
      {props.children}
    </button>
  );
}

/** Start a loop from a template, from nothing, or from a file. */
export function NewLoopDialog(props: { open: boolean; onClose: () => void; onPick: (def: LoopDef | undefined) => void; onImport: () => void }) {
  const [templates] = createResource(async () => {
    try {
      return await loopsApi().templates();
    } catch {
      return TEMPLATES;
    }
  });
  const kinds = (d: LoopDef) => ({ agents: d.nodes.filter((n) => n.spec.type === "agent").length, scripts: d.nodes.filter((n) => n.spec.type === "script").length, gates: d.nodes.filter((n) => n.spec.type === "humanGate").length });
  return (
    <Dialog open={props.open} onClose={props.onClose} size="lg" title={t("loops.new.title")} description={t("loops.new.desc")} footer={<Button variant="secondary" onClick={props.onClose}>{t("loops.cancel")}</Button>}>
      <div class="loops-templates" role="list">
        <For each={templates() ?? []}>
          {(d) => (
            <div role="listitem">
              <Choice title={d.name} description={d.description} icon={ListChecks} label={t("loops.new.fromTemplate", { name: d.name })} onClick={() => props.onPick(structuredClone(d))}>
                <span class="loops-hint">{t("loops.new.counts", { ...kinds(d), mode: t(MODE_CHOICES.find((m) => m.mode === d.approval)?.label ?? "loops.mode.ask") })}</span>
              </Choice>
            </div>
          )}
        </For>
        <div role="listitem"><Choice title={t("loops.new.blank")} description={t("loops.new.blankDesc")} icon={Plus} onClick={() => props.onPick(undefined)} /></div>
        <div role="listitem"><Choice title={t("loops.new.import")} description={t("loops.new.importDesc")} icon={FileJson} onClick={props.onImport} /></div>
      </div>
      <Show when={templates.error}><p class="loops-hint">{t("loops.new.offline")}</p></Show>
    </Dialog>
  );
}
