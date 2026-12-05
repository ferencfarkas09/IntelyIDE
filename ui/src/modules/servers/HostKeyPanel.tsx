import { createEffect, createSignal, For, on, onMount, Show } from "solid-js";
import { t } from "../../i18n";
import { ipc } from "../../ipc";
import type { HostKeyReport } from "../../ipc/servers";
import { Badge, Button, Copy, Icon, Input, ShieldAlert, ShieldCheck, Spinner, toast } from "../../ui-kit";
import { messageOf } from "./store";

export type HostKeyPhase = "scanning" | "error" | "unknown" | "known" | "trusted" | "changed";

/**
 * The host key of one server: asks the server for it, shows the SHA256 fingerprint and the randomart, and saves it only when the person
 * presses Trust. A changed key is refused: there is no Trust button for it, only "Forget saved key" behind a typed host name, and then a new
 * scan that has to be trusted again. Used by the wizard and by the "host key changed" review of a card.
 */
export function HostKeyPanel(props: { host: string; port: number; onPhase?: (p: HostKeyPhase) => void; onForgotten?: () => void }) {
  const [phase, setPhase] = createSignal<HostKeyPhase>("scanning");
  const [report, setReport] = createSignal<HostKeyReport | undefined>(undefined);
  const [error, setError] = createSignal<string | undefined>(undefined);
  const [notice, setNotice] = createSignal<string | undefined>(undefined);
  const [busy, setBusy] = createSignal(false);
  const [typed, setTyped] = createSignal("");
  const [forgetError, setForgetError] = createSignal<string | undefined>(undefined);
  let runId = 0;

  createEffect(on(phase, (p) => props.onPhase?.(p)));

  const scan = async () => {
    const mine = ++runId;
    setPhase("scanning");
    setError(undefined);
    try {
      const r = await ipc.servers.hostKeyScan(props.host, props.port);
      if (mine !== runId) return;
      setReport(r);
      setPhase(r.status);
    } catch (e) {
      if (mine !== runId) return;
      setReport(undefined);
      setError(t("srvWiz.hostkey.scanFailed", { message: messageOf(e) }));
      setPhase("error");
    }
  };
  onMount(() => void scan());

  const first = () => report()?.offered[0];

  const trust = async () => {
    const k = first();
    if (!k || busy()) return;
    setBusy(true);
    setError(undefined);
    try {
      await ipc.servers.hostKeyTrust(props.host, props.port, k.fingerprint);
      setPhase("trusted");
      setNotice(t("srvWiz.hostkey.trusted"));
    } catch (e) {
      setError(t("srvWiz.hostkey.trustFailed", { message: messageOf(e) }));
    } finally {
      setBusy(false);
    }
  };

  const forget = async (ev?: Event) => {
    ev?.preventDefault();
    // the typed name has to be the host exactly: no trimming, no case folding
    if (busy() || typed() !== props.host) return;
    setBusy(true);
    setForgetError(undefined);
    try {
      await ipc.servers.hostKeyForget(props.host, props.port, typed());
      setTyped("");
      setNotice(t("srvWiz.hostkey.forgotten"));
      props.onForgotten?.();
      await scan();
    } catch (e) {
      setForgetError(t("srvWiz.hostkey.forgetFailed", { message: messageOf(e) }));
    } finally {
      setBusy(false);
    }
  };

  const copy = async (fp: string) => {
    try {
      if (!navigator.clipboard) throw new Error("no clipboard");
      await navigator.clipboard.writeText(fp);
      toast.success(t("srvWiz.hostkey.copied"));
    } catch {
      /* the fingerprint is on the screen to read */
    }
  };

  return (
    <div class="srv-hk" data-phase={phase()}>
      <Show when={phase() === "scanning"}>
        <p class="srv-hk__scanning" role="status">
          <Spinner size={14} /> {t("srvWiz.hostkey.scanning", { host: props.host })}
        </p>
      </Show>
      <Show when={error()}>
        {(m) => (
          <p class="srv-form__error" role="alert">
            {m()}
          </p>
        )}
      </Show>

      <Show when={phase() === "changed"}>
        <div class="srv-hk__changed" role="alert">
          <h4 class="srv-hk__changed-title">
            <Icon icon={ShieldAlert} size={16} /> {t("srvWiz.hostkey.changedTitle")}
          </h4>
          <p>{t("srvWiz.hostkey.changedBody")}</p>
        </div>
        <dl class="srv-hk__compare">
          <For each={report()?.saved ?? []}>
            {(k) => (
              <div>
                <dt>{t("srvWiz.hostkey.saved")}</dt>
                <dd>
                  <code title={k.fingerprint}>{k.fingerprint}</code> <Badge size="sm">{k.keyType}</Badge>
                </dd>
              </div>
            )}
          </For>
          <For each={report()?.offered ?? []}>
            {(k) => (
              <div>
                <dt>{t("srvWiz.hostkey.offered")}</dt>
                <dd>
                  <code title={k.fingerprint}>{k.fingerprint}</code> <Badge size="sm" tone="danger">{k.keyType}</Badge>
                </dd>
              </div>
            )}
          </For>
        </dl>
        <form class="srv-hk__forget" onSubmit={(e) => void forget(e)} noValidate>
          <h4 class="srv-panel__title">{t("srvWiz.hostkey.forgetHeading")}</h4>
          <label class="srv-hk__label" for="srv-hk-typed">
            {t("srvWiz.hostkey.forgetLabel", { host: props.host })}
          </label>
          <div class="srv-hk__forget-row">
            <Input id="srv-hk-typed" size="sm" value={typed()} autocomplete="off" autocapitalize="off" spellcheck={false} onInput={(e) => setTyped(e.currentTarget.value)} />
            <Button type="submit" size="sm" variant="danger" loading={busy()} disabled={typed() !== props.host}>
              {t("srvWiz.hostkey.forget")}
            </Button>
          </div>
          <Show when={forgetError()}>
            {(m) => (
              <p class="srv-form__error" role="alert">
                {m()}
              </p>
            )}
          </Show>
        </form>
      </Show>

      <Show when={phase() === "unknown" || phase() === "known" || phase() === "trusted"}>
        <Show when={phase() === "known"}>
          <p class="srv-result" data-tone="ok" role="status">
            <Icon icon={ShieldCheck} size={14} /> {t("srvWiz.hostkey.known")}
          </p>
        </Show>
        <For each={report()?.offered ?? []}>
          {(k, i) => (
            <div class="srv-hk__key">
              <dl class="srv-hk__facts">
                <div>
                  <dt>{t("srvWiz.hostkey.type")}</dt>
                  <dd>{k.keyType}</dd>
                </div>
                <div>
                  <dt>{t("srvWiz.hostkey.fingerprint")}</dt>
                  <dd class="srv-hk__fp">
                    <code title={k.fingerprint} data-testid="fingerprint">{k.fingerprint}</code>
                    <Button size="sm" variant="ghost" icon={Copy} aria-label={t("srvWiz.hostkey.copy")} title={t("srvWiz.hostkey.copy")} onClick={() => void copy(k.fingerprint)} />
                  </dd>
                </div>
              </dl>
              <Show when={k.randomart && i() === 0}>
                <pre class="srv-hk__art" role="img" aria-label={t("srvWiz.hostkey.randomart", { fingerprint: k.fingerprint })}>{k.randomart}</pre>
              </Show>
            </div>
          )}
        </For>
        <Show when={phase() === "unknown"}>
          <div class="srv-hk__trust">
            <Button variant="primary" icon={ShieldCheck} loading={busy()} onClick={() => void trust()}>
              {t("srvWiz.hostkey.trust")}
            </Button>
          </div>
        </Show>
        <Show when={phase() === "trusted"}>
          <p class="srv-result" data-tone="ok" role="status">
            <Icon icon={ShieldCheck} size={14} /> {t("srvWiz.hostkey.trusted")}
          </p>
        </Show>
      </Show>

      <Show when={notice() && phase() !== "trusted"}>
        <p class="srv-hk__notice" role="status">{notice()}</p>
      </Show>
      <Show when={phase() === "error"}>
        <div class="srv-actions">
          <Button size="sm" variant="secondary" onClick={() => void scan()}>
            {t("srvWiz.hostkey.rescan")}
          </Button>
        </div>
      </Show>
    </div>
  );
}
