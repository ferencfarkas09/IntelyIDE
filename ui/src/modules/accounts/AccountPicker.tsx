import { createEffect, createMemo, on, onMount, Show } from "solid-js";
import { t } from "../../i18n";
import { openSettings } from "../../platform/settings";
import { Button, Select } from "../../ui-kit";
import { accounts, accountState, ensureAccounts, refreshStatus } from "./store";
import "./accounts.css";

/** New run: which Claude account the run works with. Not there at all until a second account exists. */
export function AccountPicker(props: { value: string | undefined; onChange: (id: string | undefined) => void; offered: boolean; disabled?: boolean; onSettings?: () => void }) {
  onMount(ensureAccounts);
  const options = createMemo(() => [{ value: "", label: t("accounts.own") }, ...accounts().map((a) => ({ value: a.id, label: a.name }))]);
  const shown = () => props.offered && accounts().length > 0;
  // asked when it is picked, so a login that ran out is said before the run starts and not by its first error
  createEffect(on(() => (shown() ? props.value : undefined), (id) => id && void refreshStatus(id)));
  const signedOut = () => !!props.value && accountState(props.value)?.loggedIn === false;
  return (
    <Show when={shown()}>
      <div class="newrun__field" data-testid="account-picker">
        <span class="newrun__label">{t("accounts.pick.label")}</span>
        <Select wrapperClass="account-pick" aria-label={t("accounts.pick.label")} value={props.value ?? ""} options={options()} onChange={(id) => props.onChange(id || undefined)} disabled={props.disabled} />
        <Show when={signedOut()}>
          <small class="account-warn" role="status">
            {t("accounts.pick.signedOut")}{" "}
            <Button size="sm" variant="ghost" onClick={() => (props.onSettings?.(), openSettings("accounts"))}>{t("accounts.pick.settings")}</Button>
          </small>
        </Show>
      </div>
    </Show>
  );
}
