import { onMount } from "solid-js";
import { t } from "../../i18n";
import { Badge } from "../../ui-kit";
import { accountName, accountOf, ensureAccounts } from "./store";
import "./accounts.css";

/** The same in the narrow row of the run list: only the colour, with the name for a pointer and a screen reader. */
export function AccountDot(props: { id: string }) {
  onMount(ensureAccounts);
  const label = () => t("accounts.chip", { name: accountName(props.id) });
  return <span class="account-dot" data-color={accountOf(props.id)?.color} role="img" aria-label={label()} title={label()} data-testid="account-dot" />;
}

/** The Claude account a run works with: its colour and its name. A run with the computer's own login has no chip. */
export function AccountChip(props: { id: string }) {
  onMount(ensureAccounts);
  return (
    <Badge size="sm" class="account-chip" title={t("accounts.chip", { name: accountName(props.id) })}>
      <span class="account-dot" data-color={accountOf(props.id)?.color} aria-hidden="true" />
      <span class="account-chip__name" data-testid="account-chip">{accountName(props.id)}</span>
    </Badge>
  );
}
