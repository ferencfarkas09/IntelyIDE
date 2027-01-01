import { createSignal, Match, onCleanup, Show, Switch } from "solid-js";
import { Button, Download, toast } from "../../ui-kit";
import { t, type MessageKey } from "../../i18n";
import { ipc } from "../../ipc";
import { errorText } from "../../store/snapshots";
import type { SdkInstallPlan, SdkProgress } from "../../ipc/sdk";

type Step = { at: "idle" } | { at: "asking" } | { at: "confirm"; plan: SdkInstallPlan } | { at: "installing"; progress?: SdkProgress } | { at: "done"; version: string } | { at: "failed"; why: string };

const codeOf = (e: unknown): string | undefined => (typeof e === "object" && e !== null && "code" in e ? String((e as { code: unknown }).code) : undefined);
const KNOWN = new Set(["sdkPlanChanged", "sdkSetupNetwork", "sdkSetupBusy", "nodeNotFound"]);

/** Why an install did not happen: a sentence for what the person can do something about, with the installer's own words after it. */
export const installErrorText = (e: unknown): string => {
  const code = codeOf(e);
  return code && KNOWN.has(code) ? `${t(`providers.sdk.install.err.${code}` as MessageKey)} ${errorText(e)}`.trim() : errorText(e);
};

/**
 * "Install it now": the two commands of the SDK card without a terminal. The first click only asks what would be downloaded; the download
 * starts with the second one, on the plan that was shown.
 */
export function SdkInstall(props: { onDone?: () => void }) {
  const [step, setStep] = createSignal<Step>({ at: "idle" });
  onCleanup(ipc.sdk.onProgress((p) => step().at === "installing" && setStep({ at: "installing", progress: p })));

  const ask = async () => {
    setStep({ at: "asking" });
    try {
      setStep({ at: "confirm", plan: await ipc.sdk.plan() });
    } catch (e) {
      setStep({ at: "failed", why: installErrorText(e) });
    }
  };
  const install = async (plan: SdkInstallPlan) => {
    setStep({ at: "installing" });
    try {
      const now = await ipc.sdk.install(plan.planId);
      if (!now.ok) return void setStep({ at: "failed", why: `${now.code ?? ""}: ${now.detail ?? ""}` });
      setStep({ at: "done", version: now.version ?? plan.version });
      toast.success(t("providers.sdk.install.done", { version: now.version ?? plan.version }));
      props.onDone?.();
    } catch (e) {
      setStep({ at: "failed", why: installErrorText(e) });
    }
  };
  const progressText = (p?: SdkProgress) =>
    p?.phase === "download" && p.total > 0 ? t("providers.sdk.install.downloading", { done: p.done, total: p.total }) : p?.phase === "verify" ? t("providers.sdk.install.verifying") : t("providers.sdk.install.working");
  const as = <K extends Step["at"]>(at: K) => {
    const s = step();
    return s.at === at ? (s as Extract<Step, { at: K }>) : undefined;
  };

  return (
    <div class="sdkinstall" data-testid="sdk-install" data-step={step().at}>
      <Switch>
        <Match when={as("idle") ?? as("asking") ?? as("failed")}>
          <Show when={as("failed")}>{(f) => <p class="sdkinstall__why" role="alert">{t("providers.sdk.install.failed")} {f().why}</p>}</Show>
          <Button size="sm" variant="primary" icon={Download} loading={step().at === "asking"} onClick={() => void ask()}>
            {step().at === "failed" ? t("providers.sdk.install.again") : t("providers.sdk.install.button")}
          </Button>
        </Match>
        <Match when={as("confirm")}>
          {(c) => (
            <>
              <p class="sdkinstall__plan">{t("providers.sdk.install.confirm", { version: c().plan.version, packages: c().plan.packages, hosts: c().plan.hosts.join(", "), dir: c().plan.dir })}</p>
              <div class="sdkcard__actions">
                <Button size="sm" variant="primary" icon={Download} onClick={() => void install(c().plan)}>{t("providers.sdk.install.go")}</Button>
                <Button size="sm" variant="ghost" onClick={() => setStep({ at: "idle" })}>{t("providers.sdk.install.cancel")}</Button>
              </div>
            </>
          )}
        </Match>
        <Match when={as("installing")}>{(i) => <p class="sdkinstall__plan" role="status">{progressText(i().progress)}</p>}</Match>
        <Match when={as("done")}>{(d) => <p class="sdkinstall__plan" role="status" data-ok="">{t("providers.sdk.install.done", { version: d().version })}</p>}</Match>
      </Switch>
    </div>
  );
}
