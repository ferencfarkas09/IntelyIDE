import { createSignal, For, onMount, Show } from "solid-js";
import { t } from "../../i18n";
import { closeSettings } from "../../platform/settings";
import { Badge, Button, Dialog, IconButton, Input, Plus, toast } from "../../ui-kit";
import { Pencil, Trash2 } from "../../ui-kit/icons";
import type { ClaudeAccount } from "./api";
import { ACCOUNT_COLORS, accountErrorText, accounts, accountState, createAccount, loadAccounts, loadError, refreshStatus, removeAccount, signIn, updateAccount } from "./store";
import { ProjectAccounts } from "./ProjectAccounts";
import "./accounts.css";

/** "Signed in · max", "Not signed in", or nothing while the CLI is being asked. */
function State(props: { id?: string }) {
  const s = () => accountState(props.id);
  return (
    <Show when={s() !== undefined} fallback={<Badge size="sm">{t("accounts.state.asking")}</Badge>}>
      <Badge size="sm" tone={s()?.loggedIn ? "ok" : "warn"}>
        <span data-testid="account-state">
          {s() === null ? t("accounts.state.unknown") : s()!.loggedIn ? (s()!.plan ? t("accounts.state.plan", { plan: s()!.plan! }) : t("accounts.state.in")) : t("accounts.state.out")}
        </span>
      </Badge>
    </Show>
  );
}

/** Settings > Claude accounts: the other logins of the claude CLI on this computer. */
export default function AccountsSection() {
  const [form, setForm] = createSignal<{ account?: ClaudeAccount } | undefined>();
  const [name, setName] = createSignal("");
  const [color, setColor] = createSignal<string>(ACCOUNT_COLORS[0]);
  const [removing, setRemoving] = createSignal<ClaudeAccount | undefined>();
  const [error, setError] = createSignal<string | undefined>();
  const [busy, setBusy] = createSignal(false);

  onMount(() => {
    void refreshStatus();
    void loadAccounts().then(() => accounts().forEach((a) => void refreshStatus(a.id)));
  });

  const open = (account?: ClaudeAccount) => {
    setError(undefined);
    setName(account?.name ?? "");
    setColor(account ? (account.color ?? ACCOUNT_COLORS[0]) : (ACCOUNT_COLORS.find((c) => !accounts().some((a) => a.color === c)) ?? ACCOUNT_COLORS[0]));
    setForm({ ...(account ? { account } : {}) });
  };
  const guarded = async (work: () => Promise<void>) => {
    if (busy()) return;
    setBusy(true);
    setError(undefined);
    try {
      await work();
    } catch (e) {
      setError(accountErrorText(e));
    } finally {
      setBusy(false);
    }
  };
  // the terminal is behind the settings window, so the window makes room for it
  const login = async (id: string) => {
    if (await signIn(id)) closeSettings();
  };
  const save = () =>
    guarded(async () => {
      const old = form()?.account;
      if (old) return updateAccount(old.id, name(), color()).then(() => void setForm(undefined));
      const a = await createAccount(name(), color());
      setForm(undefined);
      await login(a.id);
    });
  const remove = () =>
    guarded(async () => {
      const a = removing()!;
      await removeAccount(a.id);
      setRemoving(undefined);
      toast.success(t("accounts.removed", { name: a.name }));
    });

  return (
    <section class="ui-formgroup accounts">
      <header class="ui-formgroup__head">
        <p class="ui-formgroup__desc">{t("accounts.section.intro")}</p>
      </header>
      <Show when={loadError()}>{(e) => <p class="account-error" role="alert">{accountErrorText(e())}</p>}</Show>
      <ul class="accounts__list" aria-label={t("accounts.section.name")} data-testid="accounts-list">
        <li class="accounts__row">
          <span class="account-dot" aria-hidden="true" />
          <span class="accounts__text">
            <span class="accounts__name">{t("accounts.own")}</span>
            <span class="accounts__note">{t("accounts.ownDesc")}</span>
          </span>
          <State />
        </li>
        <For each={accounts()}>
          {(a) => (
            <li class="accounts__row" data-testid="account-row">
              <span class="account-dot" data-color={a.color} aria-hidden="true" />
              <span class="accounts__text">
                <span class="accounts__name">{a.name}</span>
              </span>
              <State id={a.id} />
              <Button size="sm" variant={accountState(a.id)?.loggedIn ? "ghost" : "secondary"} onClick={() => void login(a.id)}>
                {accountState(a.id)?.loggedIn ? t("accounts.signIn.again") : t("accounts.signIn.button")}
              </Button>
              <IconButton icon={Pencil} size="sm" variant="ghost" label={t("accounts.edit", { name: a.name })} tooltip={t("accounts.edit", { name: a.name })} onClick={() => open(a)} />
              <IconButton icon={Trash2} size="sm" variant="ghost" label={t("accounts.remove.button", { name: a.name })} tooltip={t("accounts.remove.button", { name: a.name })} onClick={() => (setError(undefined), setRemoving(a))} />
            </li>
          )}
        </For>
      </ul>
      <div class="accounts__actions">
        <Button size="sm" variant="secondary" icon={Plus} onClick={() => open()} data-testid="account-add">{t("accounts.add")}</Button>
      </div>
      <ProjectAccounts />
      <p class="accounts__note">{t("accounts.privacy")}</p>
      <p class="accounts__note">{t("accounts.rules")}</p>

      <Dialog
        open={!!form()}
        onClose={() => setForm(undefined)}
        size="sm"
        title={form()?.account ? t("accounts.form.edit") : t("accounts.form.new")}
        description={form()?.account ? undefined : t("accounts.form.next")}
        footer={
          <>
            <Button variant="ghost" onClick={() => setForm(undefined)}>{t("accounts.cancel")}</Button>
            <Button variant="primary" loading={busy()} disabled={!name().trim()} onClick={() => void save()} data-testid="account-save">{form()?.account ? t("accounts.form.save") : t("accounts.form.create")}</Button>
          </>
        }
      >
        <form class="accounts__form" onSubmit={(e) => (e.preventDefault(), name().trim() && void save())}>
          <Input value={name()} maxLength={40} placeholder={t("accounts.form.placeholder")} aria-label={t("accounts.form.name")} onInput={(e) => setName(e.currentTarget.value)} />
          <div class="accounts__colors" role="radiogroup" aria-label={t("accounts.form.color")}>
            <For each={ACCOUNT_COLORS}>
              {(c) => (
                <label class="accounts__color">
                  <input type="radio" name="account-color" value={c} checked={color() === c} onChange={() => setColor(c)} aria-label={t(`accounts.color.${c}`)} />
                  <span class="account-dot" data-color={c} aria-hidden="true" />
                </label>
              )}
            </For>
          </div>
          <Show when={error()}>{(m) => <p class="account-error" role="alert">{m()}</p>}</Show>
        </form>
      </Dialog>

      <Dialog
        open={!!removing()}
        onClose={() => setRemoving(undefined)}
        role="alertdialog"
        size="sm"
        title={t("accounts.remove.title", { name: removing()?.name ?? "" })}
        description={t("accounts.remove.body")}
        footer={
          <>
            <Button variant="ghost" onClick={() => setRemoving(undefined)}>{t("accounts.cancel")}</Button>
            <Button variant="danger" loading={busy()} onClick={() => void remove()} data-testid="account-remove-confirm">{t("accounts.remove.confirm")}</Button>
          </>
        }
      >
        <Show when={error()}>{(m) => <p class="account-error" role="alert">{m()}</p>}</Show>
      </Dialog>
    </section>
  );
}
