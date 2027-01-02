import { createSignal, For, onMount, Show } from "solid-js";
import { t } from "../../i18n";
import { repos } from "../../store/workspace";
import { activeSummary } from "../../store/workspaces";
import { Select } from "../../ui-kit";
import { accountErrorText, accountName, accountOf, accounts, assignAccount, loadProjects, OWN_LOGIN, projects } from "./store";

/** Settings > Claude accounts: which account the open workspace and its repositories work with. Only with a second account and a workspace. */
export function ProjectAccounts() {
  const [error, setError] = createSignal<string | undefined>();
  onMount(() => void loadProjects());
  const nameOf = (id: string) => (id === OWN_LOGIN ? t("accounts.own") : accountName(id));
  const whole = () => projects()?.workspace ?? OWN_LOGIN;
  const logins = () => [{ value: OWN_LOGIN, label: t("accounts.own") }, ...accounts().map((a) => ({ value: a.id, label: a.name }))];
  const give = (repoId: string | undefined, account: string | undefined) => {
    setError(undefined);
    assignAccount(repoId, account).catch((e) => setError(accountErrorText(e)));
  };
  const Row = (row: { name: string; note?: string; repoId?: string }) => {
    const own = () => (row.repoId ? projects()!.repos[row.repoId] : whole());
    return (
      <li class="accounts__row" data-testid="account-project">
        <span class="account-dot" data-color={accountOf(own() ?? whole())?.color} aria-hidden="true" />
        <span class="accounts__text">
          <span class="accounts__name">{row.name}</span>
          <Show when={row.note}><span class="accounts__note">{row.note}</span></Show>
        </span>
        <Select
          size="sm"
          wrapperClass="accounts__give"
          aria-label={t("accounts.projects.label", { name: row.name })}
          value={own() ?? ""}
          options={row.repoId ? [{ value: "", label: t("accounts.projects.same", { name: nameOf(whole()) }) }, ...logins()] : logins()}
          onChange={(id) => give(row.repoId, id || undefined)}
        />
      </li>
    );
  };
  return (
    <Show when={accounts().length > 0 && repos().length > 0 && projects()}>
      <h3 class="accounts__head">{t("accounts.projects.title")}</h3>
      <p class="accounts__note">{t("accounts.projects.intro")}</p>
      <Show when={error()}>{(m) => <p class="account-error" role="alert">{m()}</p>}</Show>
      <ul class="accounts__list" aria-label={t("accounts.projects.title")}>
        <Row name={activeSummary()?.name ?? t("accounts.projects.workspace")} note={t("accounts.projects.workspace")} />
        <For each={repos()}>{(r) => <Row name={r.name} repoId={r.id} />}</For>
      </ul>
    </Show>
  );
}
