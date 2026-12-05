import { batch, createEffect, createSignal, For, on, onMount, Show } from "solid-js";
import { t } from "../../i18n";
import { ipc } from "../../ipc";
import type { DetectedKeys, ServerCfg, ServersCapabilities, ServerView } from "../../ipc/servers";
import { Button, ChoiceCard, Circle, CircleAlert, CircleCheck, Copy, Dialog, FormRow, Icon, Input, LiveRegion, Spinner, toast } from "../../ui-kit";
import { HostKeyPanel, type HostKeyPhase } from "./HostKeyPanel";
import { DEFAULT_MAX_AGENTS, DEFAULT_ROOT } from "./logic";
import { messageOf, removeServer, saveServer, servers } from "./store";
import { destinationOf, emptyAddress, parsePort, scrub, shortFingerprint, STEP_ORDER, validateAddress, type AddressField, type AddressValues, type WizardStep } from "./wizardLogic";

type Choice = "existing" | "generate" | "password";
type ItemState = "pending" | "started" | "done" | "failed";
interface WorkItem {
  id: "keygen" | "install" | "verify" | "password";
  state: ItemState;
}

const STEP_LABEL: Record<WizardStep, "srvWiz.steps.address" | "srvWiz.steps.hostkey" | "srvWiz.steps.credentials" | "srvWiz.steps.working" | "srvWiz.steps.done"> = {
  address: "srvWiz.steps.address",
  hostkey: "srvWiz.steps.hostkey",
  credentials: "srvWiz.steps.credentials",
  working: "srvWiz.steps.working",
  done: "srvWiz.steps.done",
};
const HEADING = { address: "srvWiz.address.heading", hostkey: "srvWiz.hostkey.heading", credentials: "srvWiz.cred.heading", working: "srvWiz.work.heading", done: "srvWiz.done.heading" } as const;
const ITEM_LABEL = { keygen: "srvWiz.work.keygen", install: "srvWiz.work.install", verify: "srvWiz.work.verify", password: "srvWiz.work.password" } as const;

/**
 * The first-login wizard: address, host key (explicit Trust), sign-in, install, verify, done. With `existing` it starts at the sign-in step of a
 * server that is already in the list (a refused password, a key to check again). A password lives only in a local signal that is emptied the
 * moment it is sent; every login is one attempt per button press and nothing is retried.
 */
export function ServerWizard(props: { existing?: ServerView; onClose: () => void }) {
  const existing = props.existing;
  const [step, setStep] = createSignal<WizardStep>(existing ? "credentials" : "address");
  const [address, setAddress] = createSignal<AddressValues>(emptyAddress());
  const [addrErrors, setAddrErrors] = createSignal<Partial<Record<AddressField, string>>>({});
  const [hostPhase, setHostPhase] = createSignal<HostKeyPhase>("scanning");
  const [cfg, setCfg] = createSignal<ServerCfg | undefined>(existing?.cfg);
  const [general, setGeneral] = createSignal<string | undefined>(undefined);
  const [busy, setBusy] = createSignal(false);
  const [caps, setCaps] = createSignal<ServersCapabilities | undefined>(undefined);
  const [detected, setDetected] = createSignal<DetectedKeys | undefined>(undefined);
  const passwordOnly = existing?.cfg.auth === "password";
  const [choice, setChoice] = createSignal<Choice>(passwordOnly ? "password" : "existing");
  const [keyPath, setKeyPath] = createSignal(existing?.cfg.identityFile ?? "");
  const [inSshDir, setInSshDir] = createSignal(false);
  const [password, setPassword] = createSignal("");
  const [ack, setAck] = createSignal(false);
  const [items, setItems] = createSignal<WorkItem[]>([]);
  const [credError, setCredError] = createSignal<string | undefined>(undefined);
  const [attempted, setAttempted] = createSignal(false);
  const [manual, setManual] = createSignal<string | undefined>(undefined);
  const [generated, setGenerated] = createSignal<{ path: string; inSshDir: boolean } | undefined>(undefined);
  const [live, setLive] = createSignal("");
  let heading: HTMLHeadingElement | undefined;
  let closed = false;

  const passwordsOk = () => caps()?.passwords === true;
  const fingerprint = () => existing?.hostKey?.fingerprint;

  onMount(() => {
    void ipc.servers.capabilities().then(setCaps, () => setCaps({ platform: "windows", passwords: false, keygen: false }));
  });

  // The key list is read when the sign-in step is shown (a directory listing, no ssh).
  createEffect(
    on(step, (s) => {
      if (s === "credentials" && !detected()) void ipc.servers.detectKeys().then(setDetected, () => setDetected({ keys: [], agent: false }));
    }),
  );
  // A step change moves focus once, to the new step's heading: not to a field, and never while a person types elsewhere.
  createEffect(on(step, () => queueMicrotask(() => heading?.focus()), { defer: true }));

  const stepNumber = () => STEP_ORDER.indexOf(step()) + 1;
  const total = STEP_ORDER.length;
  const title = () => (existing ? t("srvWiz.title.signIn", { name: existing.cfg.name }) : t("srvWiz.title.add"));

  // ---- address ----
  const setField = (patch: Partial<AddressValues>) => setAddress({ ...address(), ...patch });
  const submitAddress = () => {
    const errs = validateAddress(address());
    const out: Partial<Record<AddressField, string>> = {};
    for (const [k, v] of Object.entries(errs)) out[k as AddressField] = t(v);
    setAddrErrors(out);
    if (Object.keys(out).length > 0) return;
    setGeneral(undefined);
    setHostPhase("scanning");
    setStep("hostkey");
  };

  // ---- host key -> save the entry (switched off until the end) ----
  const hostReady = () => hostPhase() === "known" || hostPhase() === "trusted";
  const base = () => {
    const a = address();
    return { name: a.name.trim(), destination: destinationOf(a), port: parsePort(a.port) ?? 22, root: DEFAULT_ROOT, maxAgents: DEFAULT_MAX_AGENTS };
  };
  const afterHostKey = async () => {
    if (!hostReady() || busy()) return;
    setBusy(true);
    setGeneral(undefined);
    try {
      const saved = await saveServer({ ...base(), ...(cfg() ? { id: cfg()!.id } : {}), enabled: cfg()?.enabled ?? false });
      setCfg(saved);
      setStep("credentials");
    } catch (e) {
      setGeneral(messageOf(e));
    } finally {
      setBusy(false);
    }
  };

  // ---- sign-in ----
  const canStart = () => {
    if (busy() || !cfg()) return false;
    if (choice() === "password") return password().length > 0 && ack();
    if (choice() === "generate" && passwordsOk()) return password().length > 0;
    return true;
  };
  const startLabel = () => {
    if (choice() === "generate" && !passwordsOk() && !manual()) return t("srvWiz.work.keygen");
    if (manual()) return t("srvWiz.cred.manualDone");
    return t("srvWiz.cred.start");
  };

  const mark = (id: WorkItem["id"], state: ItemState) => setItems((l) => l.map((i) => (i.id === id ? { ...i, state } : i)));

  /** Runs the steps one after the other; the first failure stops everything, is shown on the sign-in step, and nothing is retried. */
  async function runItems(plan: { id: WorkItem["id"]; run: () => Promise<{ ok: boolean; message?: string } | void> }[], secret: string): Promise<boolean> {
    setItems(plan.map((p) => ({ id: p.id, state: "pending" as ItemState })));
    setStep("working");
    for (const p of plan) {
      mark(p.id, "started");
      setLive(t(ITEM_LABEL[p.id]));
      try {
        const r = await p.run();
        if (r && !r.ok) throw new Error(r.message ?? "");
        mark(p.id, "done");
      } catch (e) {
        mark(p.id, "failed");
        const msg = scrub(messageOf(e), secret);
        if (!closed) {
          batch(() => {
            setCredError(t("srvWiz.work.failed", { message: msg }));
            setLive(msg);
            setAttempted(true);
            setStep("credentials");
          });
        }
        return false;
      }
    }
    return true;
  }

  const report = (r: { ok: boolean; message?: string; hint?: string }) => ({ ok: r.ok, message: [r.message, r.hint].filter(Boolean).join(" ") });

  const start = async (ev?: Event) => {
    ev?.preventDefault();
    const c = cfg();
    if (!canStart() || !c) return;
    setCredError(undefined);
    setBusy(true);
    // The secret leaves the signal before anything is awaited: from here on it exists only in this call.
    const secret = password();
    setPassword("");
    try {
      let ok = false;
      if (choice() === "existing") {
        await saveServer({ ...c, auth: "key", identityFile: keyPath() });
        ok = await runItems([{ id: "verify", run: async () => report(await ipc.servers.verify(c.id)) }], "");
      } else if (choice() === "password") {
        ok = await runItems([{ id: "password", run: async () => report(await ipc.servers.passwordSet(c.id, secret)) }], secret);
      } else if (!passwordsOk()) {
        if (manual()) {
          ok = await runItems([{ id: "verify", run: async () => report(await ipc.servers.verify(c.id)) }], "");
        } else {
          const done = await runItems([{ id: "keygen", run: async () => void (setGenerated({ path: (await ipc.servers.keygen(c.id, inSshDir())).path, inSshDir: inSshDir() })) }], "");
          if (done) {
            setManual(await ipc.servers.installCommand(c.id));
            setStep("credentials");
          }
        }
      } else {
        const plan: Parameters<typeof runItems>[0] = [];
        if (!generated() || generated()!.inSshDir !== inSshDir()) plan.push({ id: "keygen", run: async () => void setGenerated({ path: (await ipc.servers.keygen(c.id, inSshDir())).path, inSshDir: inSshDir() }) });
        plan.push({ id: "install", run: () => ipc.servers.keyInstall(c.id, secret).then(() => undefined) });
        plan.push({ id: "verify", run: async () => report(await ipc.servers.verify(c.id)) });
        ok = await runItems(plan, secret);
      }
      if (ok) {
        setLive(t("srvWiz.done.heading"));
        setStep("done");
      }
    } catch (e) {
      setCredError(t("srvWiz.work.failed", { message: scrub(messageOf(e), secret) }));
      setAttempted(true);
      setStep("credentials");
    } finally {
      setBusy(false);
    }
  };

  // ---- end ----
  const finish = async () => {
    const c = cfg();
    if (busy()) return;
    if (existing || !c) return props.onClose();
    setBusy(true);
    try {
      await saveServer({ ...c, enabled: true });
      closed = true;
      props.onClose();
    } catch (e) {
      setGeneral(t("srvWiz.done.saveFailed", { message: messageOf(e) }));
    } finally {
      setBusy(false);
    }
  };

  const cancel = async () => {
    if (step() === "working") return;
    if (step() === "done") return void finish();
    closed = true;
    setPassword("");
    const c = cfg();
    // a server that this wizard made and that never got to the end is taken back, with its key
    if (!existing && c) await removeServer(c.id).catch(() => undefined);
    props.onClose();
  };

  const back = () => {
    setGeneral(undefined);
    if (step() === "hostkey") setStep("address");
    else if (step() === "credentials" && !existing) setStep("hostkey");
  };

  const primary = () => {
    switch (step()) {
      case "address":
        return submitAddress();
      case "hostkey":
        return void afterHostKey();
      case "credentials":
        return void start();
      case "done":
        return void finish();
    }
  };

  const copyManual = async () => {
    try {
      if (!navigator.clipboard) throw new Error("no clipboard");
      await navigator.clipboard.writeText(manual() ?? "");
      toast.success(t("srvWiz.cred.manualCopied"));
    } catch {
      /* the command is on the screen */
    }
  };

  const idOf = (n: string) => `srv-wiz-${n}`;
  const ErrorLine = (p: { text: string | undefined }) => (
    <Show when={p.text}>
      {(m) => (
        <p class="srv-form__error" role="alert">
          {m()}
        </p>
      )}
    </Show>
  );

  const footer = () => (
    <>
      <Show when={(step() === "hostkey" || (step() === "credentials" && !existing)) && !busy()}>
        <Button variant="ghost" onClick={back}>
          {t("srvWiz.back")}
        </Button>
      </Show>
      <span class="srv-actions__sep" />
      <Show when={step() !== "done"}>
        <Button variant="ghost" disabled={step() === "working"} onClick={() => void cancel()}>
          {t("srvWiz.cancel")}
        </Button>
      </Show>
      <Show when={step() === "address"}>
        <Button variant="primary" onClick={primary}>
          {t("srvWiz.address.scan")}
        </Button>
      </Show>
      <Show when={step() === "hostkey"}>
        <Button variant="primary" loading={busy()} disabled={!hostReady()} onClick={primary}>
          {t("srvWiz.continue")}
        </Button>
      </Show>
      <Show when={step() === "credentials"}>
        <Button variant="primary" loading={busy()} disabled={!canStart()} onClick={primary}>
          {startLabel()}
        </Button>
      </Show>
      <Show when={step() === "done"}>
        <Button variant="primary" loading={busy()} onClick={primary}>
          {existing ? t("srvWiz.close") : t("srvWiz.finish")}
        </Button>
      </Show>
    </>
  );

  return (
    <Dialog
      open
      onClose={() => void cancel()}
      closeOnEscape={step() !== "working"}
      closeOnBackdrop={false}
      title={title()}
      description={t("srvWiz.step", { n: stepNumber(), total, name: t(STEP_LABEL[step()]) })}
      size="lg"
      class="srv-wiz"
      footer={<div class="srv-wiz__footer">{footer()}</div>}
    >
      <div
        class="srv-wiz__body"
        onKeyDown={(e) => {
          // Enter on the step heading (where focus lands) goes on to the next step, as it does in a field.
          if (e.key === "Enter" && e.target instanceof HTMLHeadingElement) primary();
        }}
      >
        <LiveRegion message={live()} />
        <h3 class="srv-wiz__heading" tabindex="-1" ref={heading} data-autofocus={step() === "address" ? undefined : ""}>
          {t(HEADING[step()])}
        </h3>

        <Show when={step() === "address"}>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              submitAddress();
            }}
            noValidate
          >
            <p class="srv-form__note">{t("srvWiz.address.intro")}</p>
            <FormRow label={t("srvWiz.address.name")} labelFor={idOf("name")} description={addrErrors().name ? <span class="srv-err" role="alert">{addrErrors().name}</span> : t("srvWiz.address.nameHint")}>
              <Input id={idOf("name")} data-autofocus size="sm" value={address().name} invalid={!!addrErrors().name} placeholder="Build server" autocomplete="off" onInput={(e) => setField({ name: e.currentTarget.value })} />
            </FormRow>
            <FormRow label={t("srvWiz.address.host")} labelFor={idOf("host")} description={addrErrors().host ? <span class="srv-err" role="alert">{addrErrors().host}</span> : t("srvWiz.address.hostHint")}>
              <Input id={idOf("host")} size="sm" value={address().host} invalid={!!addrErrors().host} placeholder="build1.example.test" autocomplete="off" autocapitalize="off" spellcheck={false} onInput={(e) => setField({ host: e.currentTarget.value })} />
            </FormRow>
            <FormRow label={t("srvWiz.address.user")} labelFor={idOf("user")} description={addrErrors().user ? <span class="srv-err" role="alert">{addrErrors().user}</span> : t("srvWiz.address.userHint")}>
              <Input id={idOf("user")} size="sm" value={address().user} invalid={!!addrErrors().user} placeholder="dev" autocomplete="off" autocapitalize="off" spellcheck={false} onInput={(e) => setField({ user: e.currentTarget.value })} />
            </FormRow>
            <FormRow label={t("srvWiz.address.port")} labelFor={idOf("port")} description={addrErrors().port ? <span class="srv-err" role="alert">{addrErrors().port}</span> : t("srvWiz.address.portHint")}>
              <Input id={idOf("port")} size="sm" inputmode="numeric" value={address().port} invalid={!!addrErrors().port} onInput={(e) => setField({ port: e.currentTarget.value })} />
            </FormRow>
            <button type="submit" hidden />
          </form>
        </Show>

        <Show when={step() === "hostkey"}>
          <p class="srv-form__note">{t("srvWiz.hostkey.intro")}</p>
          <HostKeyPanel host={address().host.trim()} port={parsePort(address().port) ?? 22} onPhase={setHostPhase} />
          <ErrorLine text={general()} />
        </Show>

        <Show when={step() === "credentials"}>
          <form onSubmit={(e) => void start(e)} noValidate>
            <Show when={existing}>
              {(v) => <p class="srv-form__note">{passwordOnly ? t("srvWiz.signIn.passwordBody") : t("srvWiz.signIn.keyBody", { name: v().cfg.name })}</p>}
            </Show>
            <Show when={!existing}>
              <p class="srv-form__note">{t("srvWiz.cred.intro")}</p>
            </Show>
            <Show when={fingerprint()}>
              {(fp) => <p class="srv-card__dest" title={fp()}>{t("srvWiz.done.fingerprint", { fingerprint: shortFingerprint(fp()) })}</p>}
            </Show>

            <Show when={!passwordOnly}>
              <div class="srv-wiz__choices" role="radiogroup" aria-label={t("srvWiz.cred.heading")}>
                <ChoiceCard type="radio" name={idOf("choice")} value="existing" checked={choice() === "existing"} onChange={() => setChoice("existing")} title={t("srvWiz.cred.existing")} description={t("srvWiz.cred.existingDesc")} />
                <Show when={choice() === "existing"}>
                  <fieldset class="srv-wiz__keys">
                    <legend>{t("srvWiz.cred.keyList")}</legend>
                    <ChoiceCard type="radio" name={idOf("key")} value="" checked={keyPath() === ""} onChange={() => setKeyPath("")} title={detected()?.agent ? t("srvWiz.cred.keyAutoAgent") : t("srvWiz.cred.keyAuto")} />
                    <For each={detected()?.keys ?? []}>
                      {(k) => <ChoiceCard type="radio" name={idOf("key")} value={k.path} checked={keyPath() === k.path} onChange={() => setKeyPath(k.path)} title={k.name} description={[k.keyType, k.fingerprint ? shortFingerprint(k.fingerprint) : undefined, k.path].filter(Boolean).join("  ")} mono />}
                    </For>
                    <Show when={detected() && detected()!.keys.length === 0}>
                      <p class="srv-form__note">{t("srvWiz.cred.keyNone")}</p>
                    </Show>
                  </fieldset>
                </Show>
                <Show when={caps()?.keygen !== false}>
                  <ChoiceCard type="radio" name={idOf("choice")} value="generate" checked={choice() === "generate"} onChange={() => setChoice("generate")} title={t("srvWiz.cred.generate")} description={t("srvWiz.cred.generateDesc")} />
                </Show>
                <Show when={choice() === "generate"}>
                  <div class="srv-wiz__sub">
                    <ChoiceCard type="checkbox" checked={inSshDir()} onChange={setInSshDir} title={t("srvWiz.cred.inSshDir")} disabled={!!manual() || !!generated()} />
                    <p class="srv-form__note">{t("srvWiz.cred.keyNote")}</p>
                    <Show when={passwordsOk()}>
                      <FormRow label={t("srvWiz.cred.oneTime")} labelFor={idOf("otp")} description={t("srvWiz.cred.oneTimeHint")}>
                        <Input id={idOf("otp")} type="password" size="sm" value={password()} autocomplete="off" autocapitalize="off" spellcheck={false} onInput={(e) => setPassword(e.currentTarget.value)} />
                      </FormRow>
                    </Show>
                    <Show when={!passwordsOk() && caps()}>
                      <p class="srv-form__note">{t("srvWiz.cred.noPasswords")}</p>
                    </Show>
                    <Show when={manual()}>
                      {(cmd) => (
                        <div class="srv-wiz__manual">
                          <h4 class="srv-panel__title">{t("srvWiz.cred.manualHeading")}</h4>
                          <p class="srv-form__note">{t("srvWiz.cred.manualBody")}</p>
                          <pre class="srv-wiz__cmd" tabindex="0" aria-label={t("srvWiz.cred.manualHeading")}>{cmd()}</pre>
                          <Button size="sm" variant="secondary" icon={Copy} onClick={() => void copyManual()}>
                            {t("srvWiz.cred.manualCopy")}
                          </Button>
                        </div>
                      )}
                    </Show>
                  </div>
                </Show>
                <Show when={passwordsOk()}>
                  <ChoiceCard type="radio" name={idOf("choice")} value="password" checked={choice() === "password"} onChange={() => setChoice("password")} title={t("srvWiz.cred.password")} description={t("srvWiz.cred.passwordDesc")} />
                </Show>
              </div>
            </Show>

            <Show when={choice() === "password" && passwordsOk()}>
              <div class="srv-wiz__sub">
                <p class="srv-notice" role="note">{t("srvWiz.cred.keychainWarning")}</p>
                <FormRow label={t("srvWiz.cred.rememberLabel")} labelFor={idOf("pw")} description={t("srvWiz.cred.rememberHint")}>
                  <Input id={idOf("pw")} type="password" size="sm" value={password()} autocomplete="off" autocapitalize="off" spellcheck={false} onInput={(e) => setPassword(e.currentTarget.value)} />
                </FormRow>
                <ChoiceCard type="checkbox" checked={ack()} onChange={setAck} title={t("srvWiz.cred.ack")} />
              </div>
            </Show>

            <ErrorLine text={credError()} />
            <Show when={attempted() && credError()}>
              <p class="srv-form__note" role="status">{t("srvWiz.cred.attempt")}</p>
            </Show>
            <button type="submit" hidden />
          </form>
        </Show>

        <Show when={step() === "working"}>
          <ul class="srv-steps" aria-label={t("srvWiz.work.heading")}>
            <For each={items()}>
              {(i) => (
                <li class="srv-step" data-state={i.state === "pending" ? "pending" : i.state}>
                  <span class="srv-step__icon">
                    <Show when={i.state === "started"} fallback={<Icon icon={i.state === "done" ? CircleCheck : i.state === "failed" ? CircleAlert : Circle} size={14} />}>
                      <Spinner size={14} />
                    </Show>
                  </span>
                  <span class="srv-step__name">{t(ITEM_LABEL[i.id])}</span>
                </li>
              )}
            </For>
          </ul>
        </Show>

        <Show when={step() === "done"}>
          <p class="srv-result" data-tone="ok" role="status">
            {cfg()?.auth === "password" || choice() === "password"
              ? t("srvWiz.done.bodyPassword", { name: cfg()?.name ?? "" })
              : t("srvWiz.done.bodyKey", { name: cfg()?.name ?? "" })}
          </p>
          <Show when={fingerprint() ?? servers().find((v) => v.cfg.id === cfg()?.id)?.hostKey?.fingerprint}>
            {(fp) => <p class="srv-card__dest" title={fp()}>{t("srvWiz.done.fingerprint", { fingerprint: shortFingerprint(fp()) })}</p>}
          </Show>
          <ErrorLine text={general()} />
        </Show>
      </div>
    </Dialog>
  );
}
