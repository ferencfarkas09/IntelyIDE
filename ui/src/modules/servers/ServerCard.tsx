import { createSignal, For, Show } from "solid-js";
import { t } from "../../i18n";
import { ipc } from "../../ipc";
import type { ServerView } from "../../ipc/servers";
import { Badge, Button, Circle, CircleAlert, CircleCheck, Copy, Dialog, Download, FolderGit2, Icon, KeyRound, Lock, Pencil, RefreshCw, Server, ShieldAlert, Trash2, toast } from "../../ui-kit";
import { HostKeyReview } from "./HostKeyReview";
import { ReposPanel } from "./ReposPanel";
import { ServerWizard } from "./ServerWizard";
import { SetupPanel } from "./SetupPanel";
import { checklist, loginCommand, needsClaudeLogin, platformText, setupLabelId } from "./logic";
import { isProbing, loadServers, messageOf, probeServer, setupOf } from "./store";
import { cardChip, recoveryOf, shortFingerprint } from "./wizardLogic";

const CHECK_ICON = { ok: CircleCheck, missing: CircleAlert, unknown: Circle } as const;
type Panel = "setup" | "repos" | undefined;

export function ServerCard(props: { view: ServerView; onEdit: () => void; onDelete: () => void }) {
  const v = () => props.view;
  const status = () => v().status;
  const chip = () => cardChip(v());
  const chipLabel = () => {
    const id = chip().id;
    if (id === "needsSignIn") return t("srvWiz.chip.needsSignIn");
    if (id === "hostKeyChanged") return t("srvWiz.chip.hostKeyChanged");
    return t(`servers.chip.${id}` as const);
  };
  const recovery = () => recoveryOf(v().state, status()?.reachable);
  const passwordLogin = () => v().cfg.auth === "password";
  const [dialog, setDialog] = createSignal<"signIn" | "review" | "switch" | undefined>(undefined);
  const [switching, setSwitching] = createSignal(false);
  const [switchError, setSwitchError] = createSignal<string | undefined>(undefined);
  const [panel, setPanel] = createSignal<Panel>(undefined);
  const [probeError, setProbeError] = createSignal<string | undefined>(undefined);
  const toggle = (p: Exclude<Panel, undefined>) => setPanel(panel() === p ? undefined : p);

  const test = async () => setProbeError(await probeServer(v().cfg.id));
  const copySsh = async () => {
    try {
      const cmd = await ipc.servers.sshCommand(v().cfg.id);
      if (!navigator.clipboard) throw new Error(t("servers.copy.noClipboard"));
      await navigator.clipboard.writeText(cmd);
      toast.success(t("servers.copy.done"), cmd);
    } catch (e) {
      toast.error(t("servers.copy.failed"), messageOf(e));
    }
  };

  const copyFingerprint = async (fp: string) => {
    try {
      if (!navigator.clipboard) throw new Error(t("servers.copy.noClipboard"));
      await navigator.clipboard.writeText(fp);
      toast.success(t("srvWiz.hostkey.copied"), fp);
    } catch (e) {
      toast.error(t("servers.copy.failed"), messageOf(e));
    }
  };
  const switchToKey = async () => {
    setSwitching(true);
    setSwitchError(undefined);
    try {
      await ipc.servers.switchToKey(v().cfg.id);
      await loadServers();
      setDialog(undefined);
      toast.success(t("srvWiz.auth.switched", { name: v().cfg.name }));
      // the next step is the sign-in step, where a key is chosen
      setDialog("signIn");
    } catch (e) {
      setSwitchError(messageOf(e));
    } finally {
      setSwitching(false);
    }
  };

  return (
    <li class="srv-card" aria-label={v().cfg.name} data-disabled={v().cfg.enabled ? undefined : ""} data-chip={chip().id}>
      <div class="srv-card__head">
        <Icon icon={Server} size={16} class="srv-card__icon" />
        <h4 class="srv-card__name">{v().cfg.name}</h4>
        <span class="srv-card__dest">{v().cfg.port ? `${v().cfg.destination}:${v().cfg.port}` : v().cfg.destination}</span>
        <span class="srv-card__grow" />
        <Show when={!v().cfg.enabled}>
          <Badge size="sm">{t("servers.disabled")}</Badge>
        </Show>
        <Badge class="srv-chip" tone={chip().tone}>{chipLabel()}</Badge>
      </div>
      <p class="srv-card__meta">
        <Show when={platformText(status())}>
          <span>{platformText(status())}</span>
        </Show>
        <span>{t("servers.capacity", { running: v().running, max: v().cfg.maxAgents })}</span>
        <span>{t("servers.root", { root: v().cfg.root })}</span>
      </p>
      <div class="srv-auth">
        <Show
          when={passwordLogin()}
          fallback={
            <Badge size="sm" icon={KeyRound} data-testid="auth-badge">
              {t("srvWiz.auth.key")}
            </Badge>
          }
        >
          <Badge size="sm" tone="warn" icon={Lock} title={t("srvWiz.auth.passwordHint")} data-testid="auth-badge">
            {t("srvWiz.auth.password")}
          </Badge>
          <Button size="sm" variant="ghost" onClick={() => (setSwitchError(undefined), setDialog("switch"))}>
            {t("srvWiz.auth.switch")}
          </Button>
        </Show>
        <Show when={v().hostKey}>
          {(k) => (
            <span class="srv-hostkey">
              <span class="srv-hostkey__label">{t("srvWiz.hostKeyLine", { type: k().keyType })}</span>
              <code title={k().fingerprint} data-testid="card-fingerprint">{shortFingerprint(k().fingerprint)}</code>
              <Button size="sm" variant="ghost" icon={Copy} aria-label={t("srvWiz.hostKeyCopy")} title={t("srvWiz.hostKeyCopy")} onClick={() => void copyFingerprint(k().fingerprint)} />
            </span>
          )}
        </Show>
      </div>
      <For each={v().warnings}>
        {(w) => (
          <p class="srv-notice" role="note" data-warning={w}>
            {t(`srvWiz.warn.${w}` as const)}
          </p>
        )}
      </For>
      <Show when={recovery()}>
        {(r) => (
          <div class="srv-recovery" data-state={v().state} role="group" aria-label={t(`srvWiz.chip.${v().state === "hostKeyChanged" ? "hostKeyChanged" : "needsSignIn"}` as const)}>
            <Icon icon={v().state === "hostKeyChanged" ? ShieldAlert : CircleAlert} size={14} />
            <span class="srv-recovery__text">{t(`srvWiz.recovery.${r() === "signIn" ? "needsSignIn" : r() === "review" ? "hostKeyChanged" : "unreachable"}` as const)}</span>
            <Show when={r() === "signIn"}>
              <Button size="sm" variant="primary" onClick={() => setDialog("signIn")}>{t("srvWiz.recovery.signIn")}</Button>
            </Show>
            <Show when={r() === "review"}>
              <Button size="sm" variant="primary" onClick={() => setDialog("review")}>{t("srvWiz.recovery.review")}</Button>
            </Show>
            <Show when={r() === "testAgain"}>
              <Button size="sm" variant="secondary" icon={RefreshCw} loading={isProbing(v().cfg.id)} onClick={() => void test()}>{t("srvWiz.recovery.testAgain")}</Button>
            </Show>
          </div>
        )}
      </Show>
      <Show when={status()?.error}>
        {(e) => (
          <p class="srv-card__error" role="status">
            {e().message}
            <Show when={e().hint}>
              <span class="srv-card__hint">{e().hint}</span>
            </Show>
          </p>
        )}
      </Show>
      <Show when={probeError()}>{(m) => <p class="srv-card__error" role="alert">{m()}</p>}</Show>
      <Show when={status()?.reachable}>
        <ul class="srv-checks" aria-label={t("servers.checks")}>
          <For each={checklist(status())}>
            {(c) => (
              <li class="srv-check" data-state={c.state} data-check={c.id}>
                <Icon icon={CHECK_ICON[c.state]} size={14} />
                <span>{t(`servers.check.${c.id}` as const)}</span>
                <span class="srv-check__ver">{c.state === "ok" ? (c.version ?? t("servers.check.installed")) : t(`servers.check.${c.state}` as const)}</span>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={needsClaudeLogin(status())}>
        <p class="srv-notice" role="note">
          {t("servers.loginNotice")} <code>{loginCommand(v().cfg)}</code>
        </p>
      </Show>
      <div class="srv-actions">
        <Button size="sm" variant="secondary" icon={RefreshCw} loading={isProbing(v().cfg.id)} onClick={() => void test()}>
          {t("servers.test")}
        </Button>
        <Button size="sm" variant="secondary" icon={Download} aria-expanded={panel() === "setup"} loading={setupOf(v().cfg.id)?.running === true} onClick={() => toggle("setup")}>
          {t(setupLabelId(status()) === "update" ? "servers.update" : "servers.setUp")}
        </Button>
        <Button size="sm" variant="secondary" icon={FolderGit2} aria-expanded={panel() === "repos"} onClick={() => toggle("repos")}>
          {t("servers.repos.button")}
        </Button>
        <Button size="sm" variant="ghost" icon={Copy} onClick={() => void copySsh()}>
          {t("servers.copy.button")}
        </Button>
        <span class="srv-actions__sep" />
        <Button size="sm" variant="ghost" icon={Pencil} onClick={props.onEdit}>
          {t("servers.edit")}
        </Button>
        <Button size="sm" variant="ghost" icon={Trash2} onClick={props.onDelete}>
          {t("servers.delete")}
        </Button>
      </div>
      <Show when={panel() === "setup"}>
        <SetupPanel view={v()} />
      </Show>
      <Show when={panel() === "repos"}>
        <ReposPanel view={v()} />
      </Show>
      <Show when={dialog() === "signIn"}>
        <ServerWizard existing={v()} onClose={() => (setDialog(undefined), void loadServers())} />
      </Show>
      <Show when={dialog() === "review"}>
        <HostKeyReview view={v()} onClose={() => setDialog(undefined)} />
      </Show>
      <Dialog
        open={dialog() === "switch"}
        onClose={() => setDialog(undefined)}
        role="alertdialog"
        size="sm"
        title={t("srvWiz.auth.switchTitle", { name: v().cfg.name })}
        description={t("srvWiz.auth.switchBody")}
        footer={
          <>
            <Button variant="ghost" onClick={() => setDialog(undefined)}>{t("srvWiz.cancel")}</Button>
            <Button variant="primary" loading={switching()} onClick={() => void switchToKey()}>{t("srvWiz.auth.switch")}</Button>
          </>
        }
      >
        <Show when={switchError()}>{(m) => <p class="srv-form__error" role="alert">{m()}</p>}</Show>
      </Dialog>
    </li>
  );
}
