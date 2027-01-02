import { createEffect, createMemo, createSignal, createUniqueId, For, lazy, on, onCleanup, Show, untrack } from "solid-js";
import { Dynamic } from "solid-js/web";
import { t, type MessageKey } from "../../i18n";
import { ipc } from "../../ipc";
import type { ProviderEnforcement, ProviderInfo } from "../../ipc/providers";
import { BypassConfirmDialog } from "../../components/chat/BypassConfirmDialog";
import { modelLabel } from "../../components/chat/format";
import { ModeCards } from "../../components/chat/ModeCards";
import { NewRunSlots } from "../../components/NewRunSlots";
import { openDockTab } from "../../platform/dock";
import { openSettings } from "../../platform/settings";
import type { RoleGroup, RoleProviderCaps } from "../../ipc/roles";
import type { AgentSummary, AutoInfo, PermissionMode } from "../../store/agent-types";
import { chordLabel } from "../../platform/keymap";
import { appMode } from "../../platform/mode";
import { newRunPrefill, takeNewRunPrefill } from "../../platform/newRun";
import { agentRoles, selectAgent, selectStartingRun, startRun } from "../../store/agents";
import { beginStarting, failStarting, showStarting, startingRun } from "../../store/starting";
import { snapshots } from "../../store/snapshots";
import { repos } from "../../store/workspace";
import { activeId } from "../../store/workspaces";
import { Badge, Button, Checkbox, ChoiceCard, Dialog, RepoBadge, TextArea, toast } from "../../ui-kit";
import { CapsMatrix } from "../providers/CapsMatrix";
import { ProviderMark } from "../providers/ProviderMark";
import { providerName } from "../providers/catalog";
import { roleGate, roleKind, TIER_LABEL, TIER_TONE, tierFor } from "../providers/enforcement";
import { AutoCard, type UntrustedRole } from "./AutoCard";
import { PERMISSION_TITLES } from "../roles/rolesLogic";
import { loadServers, servers } from "../servers/store";
import { McpRunPicker, mcpStartIds } from "./mcpSeam";
import { PRESETS, startMode } from "../presets/logic";
import { SecretGuardOffer } from "../presets/SecretGuardOffer";
import { presetsEnabled } from "../presets/toggle";
import { autoReasonText, chosenProvider, claudeUnavailableReason, clampCounts, clampMode, defaultRepos, failureLines, MAC_MAX, initialMode, neutralRole, numberedPrompt, placementRows, placementSummary, planRuns, providerBlocker, providerChoices, startBlocker, startErrorText, startRequest, teamOf, teamPrompt, THIS_MAC, toggleRepo, totalRuns, type RunJob, type RunMode } from "./newRunLogic";
import { roleColor } from "./roleColors";
import { newRunOpen, setCentreView, setNewRunOpen } from "./state";
import { AUTO_PREVIEW_PATIENCE_MS, REVEAL_AFTER_MS } from "./startingLogic";
import { WhereToRun } from "./WhereToRun";
import { NewRunShare } from "../team/RunShare";
import { AttachButton, AttachmentChips } from "../attachments/Chips";
import { createComposerAttachments } from "../attachments/composer";
import { promptWithAttachments, takePendingForNewRun } from "../attachments/newRunPrompt";
import { effortChoice, isClaudeModelId, modelChoices, pickBlocker, pickRequest, restoredPick, ultracodeOffered, type RunPick } from "../runpicker/logic";
import { runPickerEnabled } from "../runpicker/toggle";
import { AccountPicker } from "../accounts/AccountPicker";
import { accountOf, accounts, loaded as accountsLoaded, loadError as accountsError, OWN_LOGIN, projectAccount } from "../accounts/store";
import { chromeRemembered, ComputerSwitches, rememberChrome, type ComputerPick } from "../computer/RunSwitches";
import { computerEnabled } from "../computer/toggle";
import "./runs.css";
import "./newrun.css";

/** Starts a run: role, repository scope, first prompt. Opened by the `runs.new` command in either mode. */
const repoLabel = (id: string) => repos().find((r) => r.id === id)?.name ?? id;
/** The model, effort and ultracode picker (an extra that starts on); loaded with the dialog's first open. */
const RunPicker = lazy(() => import("../runpicker/RunPicker"));

export function NewRunDialog() {
  const [role, setRole] = createSignal<string | undefined>(undefined);
  const [repoIds, setRepoIds] = createSignal<string[]>([]);
  const [prompt, setPrompt] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | undefined>(undefined);
  // Offered only after the engine refused with `noSafetyNet` (Rewind could not snapshot a repo); one run, then it resets.
  const [noNet, setNoNet] = createSignal(false);
  const [skipNet, setSkipNet] = createSignal(false);
  // Team: a run is shared with the team when its project is shared, unless the person switches this off for this run.
  const [shareRun, setShareRun] = createSignal(true);

  const [picked, setPicked] = createSignal<string | undefined>(undefined);
  const [providers, setProviders] = createSignal<ProviderInfo[]>([]);
  const [runnable, setRunnable] = createSignal<ReadonlySet<string>>(new Set());
  const [enforcement, setEnforcement] = createSignal<ProviderEnforcement[]>([]);

  // Auto is the default: a lead agent starts at once and hands work to the roles. `role` is today's single-role run.
  const [mode, setMode] = createSignal<RunMode>("auto");
  const [autoProvider, setAutoProvider] = createSignal("claude");
  const [autoInfo, setAutoInfo] = createSignal<AutoInfo | undefined>(undefined);
  const [autoLoading, setAutoLoading] = createSignal(true);
  // The preview has taken longer than AUTO_PREVIEW_PATIENCE_MS since the dialog opened: Start no longer waits for it.
  const [autoSlow, setAutoSlow] = createSignal(false);
  let autoSlowTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(autoSlowTimer));
  const [autoError, setAutoError] = createSignal<string | undefined>(undefined);
  const [fellBack, setFellBack] = createSignal<string | undefined>(undefined);
  const [groups, setGroups] = createSignal<RoleGroup[]>([]);
  const [noticeDone, setNoticeDone] = createSignal(true);
  let autoSeq = 0;

  // The permission mode of the run ((design notes: permission-modes-spec) 7.1). It follows the last mode used until the person clicks a card.
  const [permission, setPermission] = createSignal<PermissionMode>("automatic");
  const [touched, setTouched] = createSignal(false);
  const [lastMode, setLastMode] = createSignal<PermissionMode | undefined>(undefined);
  const [supported, setSupported] = createSignal<PermissionMode[]>([]);
  // Bypass was confirmed for THIS submit: the host refuses the mode without it, and re-opening the dialog resets it.
  const [bypassOk, setBypassOk] = createSignal(false);
  const [confirmingBypass, setConfirmingBypass] = createSignal(false);
  const [mcpValue, setMcpValue] = createSignal<string[]>([]);
  // The run picker: what the provider offers (the live list once the CLI answered), the choice, and the one remembered from the last start.
  const [caps, setCaps] = createSignal<RoleProviderCaps[]>([]);
  const [runPick, setRunPick] = createSignal<RunPick>({});
  /** "Let this run use: Chrome / Terminal": default off. Chrome follows the last start with the same repositories (`runs.chromeRepos`) until the person touches a switch; the terminal is never remembered. */
  const [account, setAccount] = createSignal<string>();
  /** What the person chose, unless that account was removed meanwhile; else what the repositories of the run have (undefined: they disagree). */
  const chosenAccount = () => (account() === OWN_LOGIN || accountOf(account()) ? account() : undefined);
  const pickedAccount = () => chosenAccount() ?? projectAccount(repoIds());
  /** The run says what the picker shows. While the list is not known the choice goes as it is and the host judges it; with no second account nothing is said. */
  const sentAccount = () => (!accountsLoaded() || accountsError() ? account() : accounts().length ? pickedAccount() : undefined);
  const accountMissing = () => accounts().length > 0 && modeProvider() === "claude" && (!whereShown() || (placed()[THIS_MAC] ?? 0) > 0) && !pickedAccount();
  const [computerPick, setComputerPick] = createSignal<ComputerPick>({});
  const [computerTouched, setComputerTouched] = createSignal(false);
  const [chromeRepos, setChromeRepos] = createSignal<unknown>([]);
  const computerOffered = () => !claudeAuto() && modeProvider() === "claude";
  const [pickTouched, setPickTouched] = createSignal(false);
  // The choice remembered from the last start, per provider and role (Auto included): `runs.lastPicks["claude:developer"]`.
  const [savedPicks, setSavedPicks] = createSignal<Record<string, { lastModel?: unknown; lastEffort?: unknown }>>({});
  // Where the runs go: how many on this Mac and on each server. Shown only when a server is enabled; with none the dialog starts one run here, as ever.
  const [counts, setCounts] = createSignal<Record<string, number>>({ [THIS_MAC]: 1 });
  const [numbering, setNumbering] = createSignal<boolean | undefined>(undefined);
  // Team mode (more than one run): Run 1 leads and alone asks the user, the others work for it. On unless the person switched it off.
  const [team, setTeam] = createSignal<boolean | undefined>(undefined);
  // Runs this Mac may take at once (`agents.maxRuns`), read when the dialog opens.
  const [macMax, setMacMax] = createSignal(MAC_MAX);
  const rows = createMemo(() => placementRows(servers(), t("runs.where.thisMac"), macMax()));
  const whereShown = () => servers().some((s) => s.cfg.enabled);
  const placed = createMemo(() => clampCounts(counts(), rows()));
  const total = () => totalRuns(placed(), rows());
  const promptId = createUniqueId();
  let modesSeq = 0;

  const current = () => agentRoles().find((r) => r.name === role());
  const claudeAuto = () => mode() === "auto" && autoProvider() === "claude";
  /** The provider this run goes to, whatever the form: the Auto provider, or the role's (picked) one. */
  const modeProvider = () => (mode() === "auto" ? autoProvider() : (provider() ?? current()?.provider ?? "claude"));
  /** The model and effort the run gets when nothing is picked: Auto's, the role's, or none known (a role switched to another provider). */
  const defaultModel = () => (claudeAuto() ? autoInfo()?.model : provider() && provider() !== current()?.provider ? undefined : current()?.model);
  const defaultEffort = () => (claudeAuto() ? autoInfo()?.effort : provider() && provider() !== current()?.provider ? undefined : current()?.effort);
  const ultraOk = () => ultracodeOffered(modeProvider(), claudeAuto());
  /** Where the picker's choice is remembered: per provider and role, Auto being a role of its own. */
  const pickKey = () => `${modeProvider()}:${claudeAuto() ? "auto" : (role() ?? "")}`;
  /** The picker shows a choice remembered from the last start of this role, not one made now. */
  const remembered = () => !pickTouched() && (!!runPick().model || !!runPick().effort);
  /** What the picker adds to the request: only what was picked (nothing while the extra is off or untouched). */
  const pickSent = () => {
    if (!runPickerEnabled()) return undefined;
    const levels = effortChoice(runPick().model?.trim() || defaultModel(), caps(), modeProvider()).levels;
    return pickRequest(runPick(), { ultracodeAllowed: ultraOk(), effortLevels: levels });
  };
  const draft = () => ({
    role: role(),
    repoIds: repoIds(),
    prompt: prompt(),
    mode: claudeAuto() ? ("auto" as const) : ("role" as const),
    permission: permission(),
    ...(McpRunPicker ? { mcpServers: mcpStartIds(mcpValue(), modeProvider()) } : {}),
    ...(pickSent() ? { pick: pickSent() } : {}),
    ...(computerPick().chrome || computerPick().terminal ? { computer: computerPick() } : {}),
    ...(sentAccount() ? { account: sentAccount()! } : {}),
  });
  const att = createComposerAttachments({ key: "newrun", get label() { return t("attach.promptLabel"); }, provider: () => (mode() === "auto" ? autoProvider() : current()?.provider ?? "claude"), caps: () => "files", root: () => document.querySelector<HTMLElement>(".newrun") ?? undefined, priority: 95, active: newRunOpen });
  const choices = createMemo(() => providerChoices(current(), providers(), runnable(), enforcement()));
  const provider = () => chosenProvider(picked(), current(), choices());
  const autoChoices = createMemo(() => {
    const neutral = neutralRole(agentRoles());
    return neutral ? providerChoices({ provider: "claude", permission: neutral.permission }, providers(), runnable(), enforcement()) : [];
  });
  /** The write gate of the chosen provider, per mode: a provider that has not proven its enforcement cannot take a mode that changes files. */
  const unavailable = createMemo(() => {
    const pid = modeProvider();
    const info = providers().find((p) => p.id === pid);
    const out: Partial<Record<PermissionMode, string>> = {};
    for (const m of supported()) {
      const gate = roleGate(pid, info?.name ?? providerName(pid), m, tierFor(enforcement(), pid, roleKind(m)).tier, info?.allowWeakWriter === true);
      if (!gate.ok && gate.reason) out[m] = gate.reason;
    }
    return out;
  });
  const usable = () => supported().filter((m) => !unavailable()[m]);
  const blocker = () =>
    startBlocker(draft(), agentRoles()) ?? (claudeAuto() && autoLoading() && !autoSlow() ? t("runs.auto.loading") : undefined) ?? (claudeAuto() ? autoReasonText(claudeUnavailableReason(providers())) || undefined : undefined) ?? providerBlocker(provider() ?? current()?.provider, choices()) ?? unavailable()[permission()] ?? (whereShown() && total() === 0 ? t("runs.where.pick") : undefined) ?? (accountMissing() ? t("accounts.pick.choose") : undefined) ?? (runPickerEnabled() && pickBlocker(runPick(), caps(), modeProvider()) ? t("runpicker.badModel") : undefined) ?? att.store.blocker();
  const untrusted = createMemo((): UntrustedRole[] =>
    claudeAuto()
      ? groups().flatMap((g) => {
          const repos = [...new Set(g.copies.filter((c) => c.trust === "untrusted" && c.repoId && repoIds().includes(c.repoId)).map((c) => repoLabel(c.repoId!)))];
          return g.delegate.reason === "untrusted" || repos.length > 0 ? (repos.length > 0 ? [{ name: g.name, repos }] : []) : [];
        })
      : [],
  );

  const applyPrefill = () => {
    const prefill = takeNewRunPrefill();
    if (!prefill) return;
    setPrompt(prefill.prompt);
    // the role first: picking it proposes its repositories, which the prefill's own list then replaces
    if (prefill.role && agentRoles().some((r) => r.name === prefill.role)) {
      setMode("role");
      setAutoProvider("claude");
      pick(prefill.role);
    }
    if (prefill.repoIds?.length) setRepoIds(prefill.repoIds);
    if (prefill.model && runPickerEnabled()) {
      setPickTouched(true);
      setRunPick({ model: prefill.model });
    }
    if (prefill.account) setAccount(prefill.account);
    if (prefill.error) setError(prefill.error);
    if (prefill.noSafetyNet) setNoNet(true);
    if (prefill.permission && prefill.permission !== ("bypass" as string)) pickMode(prefill.permission);
  };

  const pick = (name: string | undefined) => {
    setRole(name);
    setPicked(undefined);
    setRepoIds(defaultRepos(agentRoles().find((r) => r.name === name), repos().map((r) => r.id)));
  };

  /** "Run as role...": today's pickers, starting at the first role. */
  const enterRoleMode = () => {
    setMode("role");
    setAutoProvider("claude");
    pick(agentRoles()[0]?.name);
  };
  const backToAuto = () => {
    setMode("auto");
    setFellBack(undefined);
    setRole(undefined);
    setPicked(undefined);
  };
  /** Auto on another provider is one agent with its neutral read-only role; Claude is the lead with delegation. */
  const chooseAutoProvider = (id: string) => {
    setAutoProvider(id);
    setPicked(undefined);
    if (id === "claude") return setRole(undefined);
    setRole(neutralRole(agentRoles())?.name);
    setPicked(id);
  };
  const loadAuto = () => {
    const n = ++autoSeq;
    setAutoLoading(true);
    // Once the preview has been slow it stays "slow" for as long as the dialog is open (picking another repository must not hold Start back again).
    clearTimeout(autoSlowTimer);
    if (!untrack(autoSlow)) autoSlowTimer = setTimeout(() => n === autoSeq && setAutoSlow(true), AUTO_PREVIEW_PATIENCE_MS);
    ipc.agentsAutoInfo(repoIds(), permission()).then(
      (info) => n === autoSeq && (setAutoInfo(info), setAutoError(undefined)),
      (e) => n === autoSeq && (setAutoInfo(undefined), setAutoError((e as { message?: string } | null)?.message ?? String(e))),
    ).finally(() => n === autoSeq && (clearTimeout(autoSlowTimer), setAutoLoading(false)));
  };
  const loadGroups = () => void ipc.roles.groups().then(setGroups, () => setGroups([]));
  const trust = async (name: string) => {
    const g = groups().find((x) => x.name === name);
    try {
      for (const c of g?.copies ?? []) if (c.trust === "untrusted" && c.contentHash && c.repoId && repoIds().includes(c.repoId)) await ipc.roles.setTrust(name, c.contentHash, true);
    } catch (e) {
      toast.error(t("roles.deleteFailed"), (e as { message?: string }).message ?? String(e));
    }
    loadGroups();
    loadAuto();
  };
  const dismissNotice = () => {
    setNoticeDone(true);
    void ipc.settings.set("roles", { derivationNoticeDone: true }).catch(() => {});
  };

  /** What the chosen provider can run in. A failure leaves the three modes every provider has. */
  const loadModes = (provider: string) => {
    const n = ++modesSeq;
    ipc.agentModes(provider).then(
      (list) => n === modesSeq && setSupported(list),
      () => n === modesSeq && setSupported(["readOnly", "ask", "edit"]),
    );
  };
  const pickMode = (m: PermissionMode) => {
    setTouched(true);
    if (m === permission()) return;
    // Bypass opens its confirmation first: the card only changes when it is confirmed, Cancel leaves the previous mode.
    if (m === "bypass") return setConfirmingBypass(true);
    setBypassOk(false);
    setPermission(m);
  };

  /** Careful / Balanced / Autonomous: the plain names of Ask, Edit automatically and Automatic, while the safety presets are on. */
  const plainModes = createMemo(() => (presetsEnabled() ? Object.fromEntries(PRESETS.map((p) => [p.mode, { label: t(`presets.${p.id}` as MessageKey), hint: t(`presets.${p.id}.desc` as MessageKey) }])) : undefined));
  /** The footer line: what the run starts with (the model and effort that apply now, and how many repositories it may work in). */
  const summary = () => {
    const model = runPick().model?.trim() || defaultModel();
    const levels = effortChoice(model, caps(), modeProvider()).levels;
    const picked = runPick().effort;
    const effort = picked && levels.includes(picked) ? picked : (defaultEffort() ?? undefined);
    return [model ? modelLabel(model) : undefined, effort ? t(`runpicker.effortLevel.${effort}` as MessageKey) : undefined, t("runs.new.summary.repos", { count: repoIds().length })].filter(Boolean).join(" · ");
  };

  // What the prompt picker and the safety presets may touch (ui/src/platform/newRunSlots.ts).
  const slotCtx = { prompt, setPrompt, repoIds, permission, pickMode, supported, unavailable, disabled: busy, close: () => setNewRunOpen(false) };

  // Opening proposes the first role and its repos; the user can change both.
  createEffect(
    on(newRunOpen, (open) => {
      if (!open) return;
      setError(undefined);
      clearTimeout(autoSlowTimer);
      setAutoSlow(false);
      setMode("auto");
      setAutoProvider("claude");
      setFellBack(undefined);
      setRole(undefined);
      setPicked(undefined);
      setRepoIds([]);
      setTouched(false);
      setBypassOk(false);
      setConfirmingBypass(false);
      setMcpValue([]);
      setRunPick({});
      setPickTouched(false);
      setComputerPick({});
      setAccount(undefined);
      setComputerTouched(false);
      setCounts({ [THIS_MAC]: 1 });
      setNumbering(undefined);
      setTeam(undefined);
      void loadServers();
      loadGroups();
      void ipc.settings.get("agents").then((v) => setMacMax(typeof v.maxRuns === "number" && Number.isInteger(v.maxRuns) ? Math.max(1, Math.min(MAC_MAX, v.maxRuns)) : MAC_MAX), () => setMacMax(MAC_MAX));
      void ipc.settings.get("roles").then((v) => setNoticeDone(v.derivationNoticeDone === true), () => {});
      // The mode used last is this dialog's default (Bypass never is); a read failure leaves the initial default.
      void ipc.settings.get("runs").then((v) => (setLastMode(startMode(v)), setChromeRepos(v.chromeRepos), setSavedPicks(v.lastPicks && typeof v.lastPicks === "object" ? (v.lastPicks as Record<string, { lastModel?: unknown; lastEffort?: unknown }>) : {})), () => {});
      // From the backend's cache; nothing is started. A failure leaves the picker with the role's own provider.
      let live = false;
      void Promise.all([ipc.providers.list(), ipc.roles.capabilities(), ipc.providers.enforcement()]).then(
        ([list, caps, enf]) => {
          setProviders(list);
          setRunnable(new Set(caps.filter((c) => c.models.length > 0).map((c) => c.provider)));
          if (!live) setCaps(caps);
          setEnforcement(enf);
        },
        () => {},
      );
      // Every model the installed Claude CLI offers (cached by the backend; the built-in models stand in until it answers or without a CLI).
      if (runPickerEnabled()) void ipc.roles.modelsLive().then((caps) => ((live = true), setCaps(caps)), () => {});
      const dropped = takePendingForNewRun(); // files dropped on the window with no composer visible
      if (dropped.length) void att.store.addDropItems(dropped);
      // Another module (Happy tasks) asked for the dialog with a prompt and a repository scope; only the form is filled.
      applyPrefill();
    }),
  );
  // The same request while the dialog is already open.
  createEffect(on(newRunPrefill, (p) => p && newRunOpen() && applyPrefill(), { defer: true }));
  // Roles arrive after the store loads; adopt the first one if "Run as role..." was opened before that.
  createEffect(() => newRunOpen() && mode() === "role" && autoProvider() === "claude" && !role() && agentRoles().length > 0 && pick(agentRoles()[0].name));
  // What Auto would start with: read on open and whenever the repositories or the mode change (Plan and Ask take no writer lease, so they do not queue).
  createEffect(on([newRunOpen, () => repoIds().join(","), permission], ([open]) => open && loadAuto()));
  // The picker follows the remembered choice until the person changes it; another provider keeps only what still fits it.
  createEffect(() => {
    if (!newRunOpen() || pickTouched() || caps().length === 0) return;
    setRunPick(restoredPick(savedPicks()[pickKey()] ?? {}, caps(), modeProvider()));
  });
  createEffect(() => {
    if (!newRunOpen() || computerTouched()) return;
    setComputerPick(computerEnabled() && chromeRemembered(chromeRepos(), repoIds()) ? { chrome: true } : {});
  });
  createEffect(
    on(modeProvider, (p) => {
      if (!untrack(pickTouched)) return;
      const now = untrack(runPick);
      const fits = now.model !== undefined && (modelChoices(untrack(caps), p).some((m) => m.id === now.model) || (p === "claude" && (now.model === "" || isClaudeModelId(now.model))));
      setRunPick({ ...(fits ? { model: now.model } : {}), ...(now.effort ? { effort: now.effort } : {}), ...(now.ultracode ? { ultracode: true } : {}) });
    }, { defer: true }),
  );
  // The modes the chosen provider supports.
  createEffect(on([newRunOpen, modeProvider], ([open, p]) => open && loadModes(p)));
  // The mode follows the defaults until a card is clicked: the last used mode, Plan for a read-only role, the nearest one the provider and its gate allow.
  createEffect(() => {
    const ok = usable();
    if (!newRunOpen() || ok.length === 0) return;
    const now = untrack(permission);
    const next = touched() ? (ok.includes(now) ? now : clampMode(now, ok)) : initialMode(lastMode(), ok, mode() === "role" ? current() : undefined);
    if (next === now) return;
    if (now === "bypass") setBypassOk(false);
    setPermission(next);
  });
  // Auto that cannot run (Claude off, kill switch, old CLI) falls back to the role picker, but only once the answer is in: never a flash of role mode while it loads.
  createEffect(() => {
    if (!newRunOpen() || autoLoading() || mode() !== "auto" || autoProvider() !== "claude") return;
    const info = autoInfo();
    if (autoError() || (info && !info.available)) {
      setFellBack(autoError() ? autoError() : autoReasonText(info?.reason) || t("runs.auto.disabled"));
      enterRoleMode();
    }
  });

  /** The form after a run has started, or has been handed to its starting card: empty for the next one. */
  const resetForm = () => {
    setPrompt("");
    setNoNet(false);
    setSkipNet(false);
    setShareRun(true);
    att.store.rotate();
  };

  // Set while a start waits for the host: closing the dialog then hands the run to its starting card instead of letting a refusal go unseen.
  // It answers whether the card is up. Until the first card exists (the prompt and its attachments are still being put together) there is
  // nothing that could show a failure, so the dialog stays; it closes by itself the moment the card appears.
  let revealNow: (() => boolean) | undefined;
  const closeDialog = () => {
    if (revealNow && !revealNow()) return;
    setNewRunOpen(false);
  };

  const start = async () => {
    if (blocker() || busy()) return;
    setBusy(true);
    setError(undefined);
    // Everything the runs are made of is taken now: once the dialog has given way to the starting cards it can be opened and changed again
    // while the host is still answering.
    const wanted = provider();
    const flags = { ...(skipNet() ? { runWithoutSafetyNet: true } : {}), ...(permission() === "bypass" && bypassOk() ? { confirmBypass: true } : {}) };
    const form = draft();
    const lead = current();
    const share = shareRun();
    const lastMode = permission();
    // the picker's choice is remembered only when the person made one (an untouched picker leaves the remembered choice as it is)
    const lastPick = pickTouched() ? pickSent() : undefined;
    const lastPicks = (() => {
      if (!lastPick) return undefined;
      const { [pickKey()]: _old, ...rest } = savedPicks();
      return lastPick.model || lastPick.effort ? { ...rest, [pickKey()]: { lastModel: lastPick.model ?? null, lastEffort: lastPick.effort ?? null } } : rest;
    })();
    // Chrome is remembered only when the person touched the switches, and only for a run that was offered them
    const chromeNext = computerTouched() && computerOffered() && computerEnabled() ? rememberChrome(chromeRepos(), form.repoIds, form.computer?.chrome === true) : undefined;
    const typed = prompt().trim();
    const jobs: RunJob[] = whereShown() ? planRuns(placed(), rows(), team() ?? true) : [{ name: "", index: 1, of: 1 }];
    const numbered = jobs.length > 1 && (numbering() ?? true);
    // A team run always carries its number and role (the lead finds its workers by it); an independent run only when numbering is on.
    const labelled = (text: string, job: RunJob) => (job.role ? teamPrompt(text, job) : numbered ? numberedPrompt(text, job) : text);
    let leadId: string | undefined; // the run id of the lead: the workers start after it and name it
    const roleName = form.mode === "auto" ? "auto" : (form.role ?? "");
    const cards: string[] = [];
    let waited = false; // the host has not answered for REVEAL_AFTER_MS
    let revealed = false; // the dialog has given way to the starting cards
    // A start that takes a while must not leave the person guessing: the dialog closes and the run opens as a card that counts the time and
    // becomes the run itself when the host answers. A quick answer (and every refusal that comes quickly) never gets here.
    const reveal = () => {
      // (a card whose run the host has already answered is gone: the first one still starting is the one to put in front)
      const waiting = cards.filter((key) => startingRun(key));
      if (!waited || revealed || waiting.length === 0) return;
      revealed = true;
      setBusy(false);
      resetForm();
      setNewRunOpen(false);
      setCentreView("run");
      if (appMode() === "editor") openDockTab("agents");
      waiting.forEach(showStarting);
      selectStartingRun(waiting[0]);
    };
    const forceReveal = () => {
      waited = true;
      reveal();
      return revealed;
    };
    const timer = setTimeout(forceReveal, REVEAL_AFTER_MS);
    revealNow = forceReveal;
    try {
      const base = await promptWithAttachments(typed, att.store);
      // One after the other, never in parallel: each start takes the writer lease and the slots the next one looks at.
      const started: AgentSummary[] = [];
      const failures: { name: string; error: unknown }[] = [];
      for (const job of jobs) {
        // Without its lead a worker would have nobody to ask: the team does not start (the lead's failure is shown)
        if (job.role === "worker" && !leadId) break;
        const key = beginStarting({ prompt: labelled(typed, job), retryPrompt: base, repoIds: form.repoIds, role: roleName, shown: revealed });
        cards.push(key);
        reveal();
        try {
          const request = startRequest({ ...form, prompt: labelled(base, job) }, lead, wanted, "location" in job ? job.location : undefined);
          const teamInfo = teamOf(job, leadId);
          const withTeam = teamInfo ? { ...request, team: teamInfo } : request;
          // "share" off travels with the start: the host records the opt-out under the new run's id before the run can emit anything
          const run = await startRun(share ? withTeam : { ...withTeam, share: false }, Object.keys(flags).length ? flags : undefined, key);
          if (job.role === "lead") leadId = run.agentId;
          started.push(run);
        } catch (e) {
          failures.push({ name: job.name, error: e });
          failStarting(key, { code: (e as { code?: string } | null)?.code, message: startErrorText(e) });
        }
      }
      const lines = failureLines(failures);
      if (started.length === 0) {
        if (revealed) {
          // The dialog is gone: the cards carry the reasons, and each one offers to edit and retry.
          toast.error(t("runs.where.someFailed", { count: failures.length }), lines.join("\n"));
          return;
        }
        // Nothing started: the dialog stays, with the reason (a single run shows the host's text as before).
        setNoNet((failures[0].error as { code?: string } | null)?.code === "noSafetyNet");
        setError(jobs.length === 1 ? startErrorText(failures[0].error) : lines.join(" "));
        return;
      }
      const run = started[0];
      if (!revealed && started.length > 1) void selectAgent(run.agentId);
      if (failures.length > 0) toast.error(t("runs.where.someFailed", { count: failures.length }), lines.join("\n"));
      void ipc.settings.set("runs", { lastMode, ...(lastPicks ? { lastPicks } : {}), ...(chromeNext ? { chromeRepos: chromeNext } : {}) }).catch(() => {});
      if (wanted && run.provider !== wanted) toast.warn(t("runs.new.otherProvider", { actual: run.provider, wanted }), t("runs.new.otherProviderDesc"));
      if (!revealed) {
        resetForm();
        setNewRunOpen(false);
        setCentreView("run");
        if (appMode() === "editor") openDockTab("agents");
      }
    } catch (e) {
      if (!revealed) {
        setNoNet((e as { code?: string } | null)?.code === "noSafetyNet");
        setError(startErrorText(e));
      }
    } finally {
      clearTimeout(timer);
      if (revealNow === forceReveal) revealNow = undefined;
      if (!revealed) setBusy(false);
    }
  };

  return (
    <>
    <Dialog
      open={newRunOpen()}
      onClose={closeDialog}
      title={t("runs.new.title")}
      description={t("runs.new.desc")}
      size="xl"
      class="newrun"
      footer={
        <>
          <span class="newrun__foot">
            <span class="newrun__summary" data-testid="newrun-summary">{summary()}</span>
            <Show when={blocker()}>
              <span class="newrun__hint">{blocker()}</span>
            </Show>
          </span>
          <Button size="xl" onClick={closeDialog}>
            {t("runs.cancel")}
          </Button>
          <Button size="xl" variant="primary" aria-label={t("runs.new.start")} aria-keyshortcuts="Meta+Enter Control+Enter" loading={busy()} disabled={!!blocker()} onClick={() => void start()}>
            {t("runs.new.start")}
            <span class="ui-btn__kbd" aria-hidden="true">{chordLabel("Mod+Enter")}</span>
          </Button>
        </>
      }
    >
      <div class="newrun__grid">
        <div class="newrun__main">
          <div class="newrun__field newrun__prompt-field">
            <label class="newrun__label" for={promptId}>{t("runs.new.promptPlaceholder")}</label>
            <TextArea
              id={promptId}
              wrapperClass="newrun__prompt"
              data-autofocus
              aria-label={t("runs.new.prompt")}
              placeholder={t("runs.new.promptExample")}
              minRows={7}
              maxRows={12}
              value={prompt()}
              onInput={(e) => setPrompt(e.currentTarget.value)}
              onPaste={att.onPaste}
              onKeyDown={(e) => (e.metaKey || e.ctrlKey) && e.key === "Enter" && (e.preventDefault(), void start())}
            />
            <AttachmentChips items={att.store.items()} provider={att.provider()} onRemove={(id) => void att.store.remove(id)} onConfirm={(id) => void att.store.confirm(id)} />
            <div class="newrun__attach"><AttachButton onFiles={att.pick} /></div>
          </div>
          <Show when={error()}>{(msg) => <p class="newrun__error" role="alert">{msg()}</p>}</Show>
          <Show when={noNet()}>
            <Checkbox checked={skipNet()} onChange={setSkipNet} label={t("runs.new.noNet")} />
          </Show>
          <NewRunSlots place="prompt" ctx={slotCtx} />
          <fieldset class="newrun__field">
            <legend class="newrun__label">
              {t("runs.new.reposLabel")}
              <span class="newrun__links">
                <Button size="sm" variant="ghost" onClick={() => setRepoIds(repos().map((r) => r.id))}>
                  {t("runs.all")}
                </Button>
                <Button size="sm" variant="ghost" onClick={() => setRepoIds([])}>
                  {t("runs.none")}
                </Button>
              </span>
            </legend>
            <div class="newrun__repos" role="group" aria-label={t("runs.repos")}>
              <For each={repos()}>
                {(r) => (
                  <ChoiceCard
                    type="checkbox"
                    class="newrun__repo"
                    checked={repoIds().includes(r.id)}
                    onChange={() => setRepoIds(toggleRepo(repoIds(), r.id))}
                    value={r.id}
                    title={r.name}
                    description={snapshots()[r.id]?.head.branch ?? snapshots()[r.id]?.head.oid?.slice(0, 7) ?? undefined}
                    mono
                    end={<RepoBadge color={r.color} badge={r.badge} size={16} />}
                  />
                )}
              </For>
            </div>
          </fieldset>
          <Show
            when={mode() === "auto"}
            fallback={
              <>
              <div class="newrun__asrole">
                <span class="newrun__asrole-title">{t("runs.new.runAs")}</span>
                <span class="newrun__asrole-hint">{t("runs.new.runAsHint")}</span>
                <Show when={autoInfo()?.available && !autoLoading()}>
                  <Button size="sm" variant="ghost" onClick={backToAuto}>{t("runs.new.backToAuto")}</Button>
                </Show>
              </div>
              <Show when={fellBack()}>{(why) => <p class="newrun__provider-note" role="status">{t("runs.new.autoUnavailable", { reason: why() })}</p>}</Show>
          <fieldset class="newrun__field">
            <legend class="newrun__label" data-minor="">{t("runs.role")}</legend>
            <div class="newrun__roles" role="radiogroup" aria-label={t("runs.role")}>
              <For each={agentRoles()}>
                {(r) => (
                  <button type="button" role="radio" class="newrun__role" aria-checked={role() === r.name} onClick={() => pick(r.name)}>
                    <span class="newrun__role-name">
                      <span class="run-card__swatch" style={{ background: roleColor(r.name) ?? "var(--text-4)" }} aria-hidden="true" />
                      {r.name}
                    </span>
                    <span class="newrun__role-desc">{r.description}</span>
                    <span class="newrun__role-chips">
                      <Badge size="sm">{modelLabel(r.model)}</Badge>
                      <Badge size="sm" title={r.effort ? undefined : t("runs.new.noEffort")}>
                        {t("runs.new.effort", { value: r.effort ?? t("runs.na") })}
                      </Badge>
                      <Badge size="sm">{PERMISSION_TITLES[r.permission]}</Badge>
                    </span>
                  </button>
                )}
              </For>
            </div>
          </fieldset>
          <Show when={choices().length > 0}>
            <fieldset class="newrun__field">
              <legend class="newrun__label" data-minor="">{t("runs.provider")}</legend>
              <div class="newrun__providers" role="radiogroup" aria-label={t("runs.provider")}>
                <For each={choices()}>
                  {(c) => (
                    <button type="button" role="radio" class="newrun__provider" aria-checked={provider() === c.id} aria-disabled={!c.ok} data-ok={c.ok ? "" : undefined} title={c.note} onClick={() => c.ok && setPicked(c.id)}>
                      <ProviderMark id={c.id} />
                      <span class="newrun__provider-name">{c.name}</span>
                      <Badge size="sm" tone={TIER_TONE[c.tier]}>{TIER_LABEL[c.tier]}</Badge>
                    </button>
                  )}
                </For>
              </div>
              <Show when={choices().find((c) => c.id === provider())?.note}>{(note) => <small class="newrun__provider-note">{note()}</small>}</Show>
              <Show when={provider()}>{(id) => <span class="newrun__provider-caps"><CapsMatrix id={id()} name={choices().find((c) => c.id === id())?.name ?? id()} /></span>}</Show>
              <Show when={choices().some((c) => !c.ok && c.id !== current()?.provider)}>
                <small class="newrun__provider-note">{t("runs.new.greyed")}</small>
              </Show>
            </fieldset>
          </Show>
              </>
            }
          >
            <fieldset class="newrun__field newrun__auto">
              <legend class="newrun__label">
                {t("runs.new.auto")}
                <span class="newrun__auto-mark">{t("runs.new.autoDefault")}</span>
              </legend>
              <p class="newrun__auto-desc">{t("runs.new.autoDesc")}</p>
              <Show when={autoChoices().length > 1}>
                <div class="newrun__providers" role="radiogroup" aria-label={t("runs.auto.provider")}>
                  <For each={autoChoices()}>
                    {(c) => (
                      <button type="button" role="radio" class="newrun__provider" aria-checked={autoProvider() === c.id} aria-disabled={!c.ok} data-ok={c.ok ? "" : undefined} title={c.note} onClick={() => c.ok && chooseAutoProvider(c.id)}>
                        <ProviderMark id={c.id} />
                        <span class="newrun__provider-name">{c.name}</span>
                        <Show when={c.id !== "claude"}>
                          <Badge size="sm" tone={TIER_TONE[c.tier]}>{TIER_LABEL[c.tier]}</Badge>
                        </Show>
                      </button>
                    )}
                  </For>
                </div>
              </Show>
              <AutoCard
                info={autoInfo()}
                loading={autoProvider() === "claude" && autoLoading()}
                otherProvider={autoProvider() === "claude" ? undefined : (providers().find((p) => p.id === autoProvider())?.name ?? autoProvider())}
                untrusted={untrusted()}
                showFirstLaunch={!noticeDone() && autoProvider() === "claude"}
                onDismissFirstLaunch={dismissNotice}
                onTrust={(name) => void trust(name)}
                onManage={() => !busy() && (setNewRunOpen(false), openSettings("roles"))}
              />
              <Show when={autoProvider() !== "claude" && provider() && choices().find((c) => c.id === provider())?.note}>{(note) => <small class="newrun__provider-note">{note()}</small>}</Show>
            </fieldset>
            <Button class="newrun__asrole-open" size="sm" variant="ghost" aria-expanded={false} onClick={enterRoleMode}>
              {t("runs.new.runAs")}
            </Button>
          </Show>
          <Show when={whereShown()}>
            <WhereToRun
              rows={rows()}
              counts={placed()}
              summary={placementSummary(placed(), rows())}
              numbering={numbering() ?? total() > 1}
              team={team() ?? true}
              showTeam={total() > 1}
              disabled={busy()}
              onCount={(key, n) => setCounts({ ...placed(), [key]: n })}
              onNumbering={setNumbering}
              onTeam={setTeam}
              onSettings={() => (setNewRunOpen(false), openSettings("servers"))}
            />
          </Show>
          <NewRunShare checked={shareRun()} onChange={setShareRun} />
        </div>
        <div class="newrun__side">
          <fieldset class="newrun__field newrun__modes-field">
            <legend class="newrun__label">{t("runs.new.freedom")}</legend>
            <NewRunSlots place="modes" ctx={slotCtx} />
            <div class="newrun__modes">
              <ModeCards layout="radio" modes={supported()} value={permission()} onChange={pickMode} label={t("modes.picker.label")} plain={plainModes()} unavailable={unavailable()} confirm={["bypass"]} disabled={busy()} />
            </div>
            <Show when={presetsEnabled()}>
              <SecretGuardOffer />
            </Show>
            <Show when={mode() === "role" && !touched() && permission() === "readOnly" && current()?.permission === "readOnly"}>
              <small class="newrun__provider-note" role="status">
                {t("modes.picker.roleReadOnly")}
              </small>
            </Show>
          </fieldset>
          <Show when={runPickerEnabled()}>
            <RunPicker
              caps={caps()}
              provider={modeProvider()}
              defaultModel={defaultModel()}
              defaultEffort={defaultEffort()}
              value={runPick()}
              onChange={(next) => (setPickTouched(true), setRunPick(next))}
              ultracodeOffered={ultraOk()}
              remembered={remembered()}
              onReset={() => (setPickTouched(true), setRunPick({}))}
              disabled={busy()}
            />
          </Show>
          <AccountPicker value={pickedAccount()} fromProject={!chosenAccount()} onChange={setAccount} offered={modeProvider() === "claude"} disabled={busy()} onSettings={() => setNewRunOpen(false)} />
          <ComputerSwitches value={computerPick()} onChange={(next) => (setComputerTouched(true), setComputerPick(next))} offered={computerOffered()} bypass={permission() === "bypass"} disabled={busy()} />
          <Show when={McpRunPicker}>
            <div class="newrun__field newrun__mcp">
              <Dynamic component={McpRunPicker} value={mcpValue()} onChange={setMcpValue} provider={modeProvider()} mode={permission()} workspaceId={activeId()} disabled={busy()} />
            </div>
          </Show>
        </div>
      </div>
    </Dialog>
    <BypassConfirmDialog
      open={confirmingBypass()}
      context="start"
      onCancel={() => setConfirmingBypass(false)}
      onConfirm={() => {
        setConfirmingBypass(false);
        setBypassOk(true);
        setPermission("bypass");
      }}
    />
    </>
  );
}
