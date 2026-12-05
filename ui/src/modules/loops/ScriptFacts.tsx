import { For, Show } from "solid-js";
import { t, type MessageKey } from "../../i18n";
import type { ApprovalMode } from "./types";

/** An argument with its boundaries visible: quoted and escaped, so `"a b"` (one argument) never looks like `a` `b` (two). */
export const quoteArg = (a: string): string => JSON.stringify(a);

/**
 * Everything a person needs to see before a script runs, in one place for the trust dialog and the confirmation card: the program,
 * every argument on its own (quoted, so the boundaries are visible), the standard input, every environment variable with its name
 * AND its value, the approval mode, what the step declares it writes (not enforced) and the time limit.
 */
export function ScriptFacts(props: { argv: string[]; stdin: string | null; env: { name: string; value: string }[]; mode: ApprovalMode; writes: string[]; timeoutSecs: number; files?: { path: string; sha256: string }[] }) {
  return (
    <dl class="loops-facts loops-scriptfacts" data-testid="loops-scriptfacts">
      <dt>{t("loops.script.program")}</dt>
      <dd><code class="loops-mono" data-testid="loops-script-program">{props.argv[0] ?? ""}</code></dd>
      <dt>{t("loops.script.args")}</dt>
      <dd>
        <Show when={props.argv.length > 1} fallback={<span class="loops-hint">{t("loops.script.noArgs")}</span>}>
          <ol class="loops-args" data-testid="loops-script-args" aria-label={t("loops.script.args")}>
            <For each={props.argv.slice(1)}>{(a) => <li><code class="loops-mono loops-arg">{quoteArg(a)}</code></li>}</For>
          </ol>
        </Show>
      </dd>
      <dt>{t("loops.script.stdin")}</dt>
      <dd><Show when={props.stdin} fallback={<span class="loops-hint">{t("loops.script.noStdin")}</span>}>{(s) => <pre class="perm__code ui-mono ui-selectable" data-testid="loops-script-stdin">{s()}</pre>}</Show></dd>
      <dt>{t("loops.script.env")}</dt>
      <dd>
        <Show when={props.env.length} fallback={<span class="loops-hint">{t("loops.script.noEnv")}</span>}>
          <ul class="loops-env" role="list" data-testid="loops-script-env">
            <For each={props.env}>{(e) => <li><code class="loops-mono">{e.name}</code> = <code class="loops-mono">{quoteArg(e.value)}</code></li>}</For>
          </ul>
        </Show>
      </dd>
      <dt>{t("loops.script.mode")}</dt>
      <dd data-testid="loops-script-mode">{t(`loops.mode.${props.mode}` as MessageKey)}</dd>
      <dt>{t("loops.script.writes")}</dt>
      <dd data-testid="loops-script-writes">
        <Show when={props.writes.length} fallback={<span class="loops-hint">{t("loops.script.noWrites")}</span>}>
          <code class="loops-mono">{props.writes.join(", ")}</code>
        </Show>
        <span class="loops-hint"> {t("loops.script.writesNote")}</span>
      </dd>
      <dt>{t("loops.script.timeout")}</dt>
      <dd>{t("loops.script.timeoutValue", { secs: props.timeoutSecs })}</dd>
      <Show when={props.files?.length}>
        <dt>{t("loops.script.files")}</dt>
        <dd>
          <ul class="loops-env" role="list" data-testid="loops-script-files">
            <For each={props.files}>{(f) => <li><code class="loops-mono">{f.path}</code> <code class="loops-mono" title={f.sha256}>{f.sha256.length === 64 ? f.sha256.slice(0, 12) : f.sha256}</code></li>}</For>
          </ul>
        </dd>
      </Show>
    </dl>
  );
}
