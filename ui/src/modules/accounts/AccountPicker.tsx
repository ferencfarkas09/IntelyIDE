import { createEffect, createMemo, on, onMount, Show } from "solid-js";
import { t } from "../../i18n";
import { openSettings } from "../../platform/settings";
import { Button, Select } from "../../ui-kit";
import { accounts, accountState, ensureAccounts, loadProjects, OWN_LOGIN, projects, refreshStatus } from "./store";
import "./accounts.css";

/**
 * New run: which Claude account the run works with (an id or `OWN_LOGIN`; undefined = the repositories have different ones, so the person
 * has to say). Not there at all until a second account exists. `fromProject`: nobody picked it, the project has it.
 */
export function AccountPicker(props: { value: string | undefined; onChange: (id: string) => void; offered: boolean; fromProject?: boolean; disabled?: boolean; onSettings?: () => void }) {
  onMount(() => {
    ensureAccounts();
    void loadProjects();
  });
  const options = createMemo(() => [{ value: OWN_LOGIN, label: t("accounts.own") }, ...accounts().map((a) => ({ value: a.id, label: a.name }))]);
  const shown = () => props.offered && accounts().length > 0;
  const other = () => (props.value && props.value !== OWN_LOGIN ? props.value : undefined);
  // asked when it is picked, so a login that ran out is said before the run starts and not by its first error
  createEffect(on(() => (shown() ? other() : undefined), (id) => id && void refreshStatus(id)));
  const signedOut = () => !!other() && accountState(other())?.loggedIn === false;
  return (
    <Show when={shown()}>
      <div class="newrun__field" data-testid="account-picker">
        <span class="newrun__label">{t("accounts.pick.label")}</span>
        <Select wrapperClass="account-pick" aria-label={t("accounts.pick.label")} value={props.value} placeholder={t("accounts.pick.choose")} options={options()} onChange={(id) => props.onChange(id)} disabled={props.disabled} />
        <Show when={signedOut()}>
          <small class="account-warn" role="status">
            {t("accounts.pick.signedOut")}{" "}
            <Button size="sm" variant="ghost" onClick={() => (props.onSettings?.(), openSettings("accounts"))}>{t("accounts.pick.settings")}</Button>
          </small>
        </Show>
        <Show when={!props.value && projects()}>
          <small class="account-warn" role="status">{t("accounts.pick.conflict")}</small>
        </Show>
        <Show when={props.fromProject && other()}>
          <small class="account-note">{t("accounts.pick.fromProject")}</small>
        </Show>
      </div>
    </Show>
  );
}
