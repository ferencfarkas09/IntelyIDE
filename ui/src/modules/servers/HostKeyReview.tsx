import { createSignal, Show } from "solid-js";
import { t } from "../../i18n";
import type { ServerView } from "../../ipc/servers";
import { Button, Dialog } from "../../ui-kit";
import { HostKeyPanel, type HostKeyPhase } from "./HostKeyPanel";
import { loadServers, probeServer } from "./store";
import { splitDestination } from "./wizardLogic";

/** The review of a changed host key from the server card: what is saved, what the server offers now, Forget behind a typed host name, and a new Trust. */
export function HostKeyReview(props: { view: ServerView; onClose: () => void }) {
  const [phase, setPhase] = createSignal<HostKeyPhase>("scanning");
  const host = () => splitDestination(props.view.cfg.destination).host;
  const ok = () => phase() === "known" || phase() === "trusted";
  const close = () => {
    props.onClose();
    // a key that was just trusted: look at the server again so the card shows what is true now
    if (ok()) void probeServer(props.view.cfg.id).then(() => loadServers());
  };
  return (
    <Dialog open onClose={close} title={t("srvWiz.recovery.reviewTitle", { name: props.view.cfg.name })} size="lg" closeOnBackdrop={false} footer={
      <Button variant={ok() ? "primary" : "secondary"} onClick={close}>
        {ok() ? t("srvWiz.recovery.reviewDone") : t("srvWiz.close")}
      </Button>
    }>
      <Show when={host()}>
        <HostKeyPanel host={host()} port={props.view.cfg.port ?? 22} onPhase={setPhase} />
      </Show>
    </Dialog>
  );
}
