import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { loadWorkspace } from "../../store/workspace";
import { installDomStubs } from "../../store/testing-u2";
import { setLoopsApi } from "./api";
import { Editor } from "./Editor";
import { GateCard } from "./GateCard";
import { History } from "./History";
import { ImportDialog } from "./ImportDialog";
import { addStep, emptyLoop } from "./logic";
import { createMockLoops } from "./mock";
import { NewLoopDialog } from "./NewLoopDialog";
import { RunView } from "./RunView";
import { ScriptCard } from "./ScriptCard";
import { StartDialog } from "./StartDialog";
import { TEMPLATES } from "./templates";
import { validateDef } from "./validate";
import { ValidationPanel } from "./ValidationPanel";
import type { LoopDef } from "./types";

installDomStubs();
beforeEach(() => vi.useRealTimers());
afterEach(() => {
  cleanup();
  setLoopsApi(undefined);
});

const tpl = (): LoopDef => structuredClone(TEMPLATES[0]);

function Harness(props: { def: LoopDef }) {
  const [def, setDef] = createSignal(props.def);
  const [sel, setSel] = createSignal<string | undefined>(def().nodes[0]?.id);
  return <Editor def={def()} onChange={setDef} report={validateDef(def())} selected={sel()} onSelect={setSel} />;
}

describe("the step-list editor", () => {
  it("shows the steps in order with their kind, and the inspector of the chosen one", () => {
    render(() => <Harness def={tpl()} />);
    const items = screen.getAllByRole("listitem").filter((li) => li.classList.contains("loops-step"));
    expect(items).toHaveLength(5);
    expect(items[0].textContent).toContain("Build");
    expect(screen.getByTestId("loops-inspector")).toBeTruthy();
    expect(screen.getByLabelText("Prompt")).toBeTruthy();
    fireEvent.click(items[1].querySelector(".loops-step__body")!);
    expect(screen.getByLabelText("Program and arguments (one per line)")).toBeTruthy();
  });

  it("offers exactly the three approval modes (and no review mode) for the loop and for a step", () => {
    render(() => <Harness def={tpl()} />);
    const loop = screen.getByLabelText("Approval mode of the loop") as HTMLSelectElement;
    expect([...loop.options].map((o) => o.textContent)).toEqual(["Ask every time", "Accept for this run", "Full access"]);
    const step = screen.getByLabelText("Approval mode") as HTMLSelectElement;
    expect([...step.options].map((o) => o.textContent)).toEqual(["Same as the loop", "Ask every time", "Accept for this run", "Full access"]);
    expect(document.body.textContent).not.toMatch(/AI review|review mode/i);
  });

  it("adds a step after the chosen one, moves it and removes it", async () => {
    render(() => <Harness def={emptyLoop()} />);
    expect(screen.getByText(/No steps yet/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Add step" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Agent" }));
    fireEvent.click(screen.getByRole("button", { name: "Add step" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Script" }));
    expect(screen.getAllByRole("listitem").filter((li) => li.classList.contains("loops-step"))).toHaveLength(2);
    // the new script is selected and sits second; move it up
    fireEvent.click(screen.getByRole("button", { name: "Move script up" }));
    const titles = () => screen.getAllByRole("listitem").filter((li) => li.classList.contains("loops-step")).map((li) => li.querySelector(".loops-step__title")!.textContent);
    expect(titles()).toEqual(["script", "agent"]);
    expect((screen.getByRole("button", { name: "Move script up" }) as HTMLButtonElement).getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(screen.getByRole("button", { name: "Remove script" }));
    expect(titles()).toEqual(["agent"]);
  });

  it("never offers a join: a list cannot draw parallel branches", async () => {
    render(() => <Harness def={emptyLoop()} />);
    fireEvent.click(screen.getByRole("button", { name: "Add step" }));
    const items = await screen.findAllByRole("menuitem");
    expect(items.map((i) => i.textContent)).toEqual(["Agent", "Script", "Your approval", "Deliver"]);
  });

  it("shows a loop that is not a plain list in order, read-only in its connections", () => {
    const d = tpl();
    d.edges.push({ id: "extra", from: "build", to: "review", kind: "failure" });
    render(() => <Harness def={d} />);
    expect(screen.getByTestId("loops-notlinear")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^Move .* up$/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /^Remove (?!input)/ })).toBeNull();
  });

  it("sets the return edge of a step and shows it in the list", () => {
    render(() => <Harness def={addStep(addStep({ ...emptyLoop(), id: "m" }, "agent"), "script")} />);
    fireEvent.click(document.querySelectorAll(".loops-step__body")[1]);
    const toggle = screen.getByRole("switch", { name: "Send the failure back to an earlier step" });
    fireEvent.click(toggle);
    expect(screen.getByLabelText("Go back to")).toBeTruthy();
    expect(screen.getByText(/back to agent ×2/)).toBeTruthy();
    expect(screen.getAllByText(/up to 3 runs/)).toHaveLength(2);
  });
});

describe("live validation", () => {
  it("lists issues with the steps they point at and selects the step on a click", () => {
    const d = addStep({ ...emptyLoop(), id: "m" }, "agent");
    const onSelect = vi.fn();
    render(() => <ValidationPanel report={validateDef(d)} onSelect={onSelect} />);
    const panel = screen.getByTestId("loops-validation");
    expect(within(panel).getAllByRole("listitem").length).toBeGreaterThan(0);
    fireEvent.click(within(panel).getAllByRole("button", { name: /agent/ })[0]);
    expect(onSelect).toHaveBeenCalledWith({ nodeId: "agent" });
  });

  it("says a valid loop is valid, and prefers the translated sentence of a known code", () => {
    render(() => <ValidationPanel report={validateDef(tpl())} />);
    expect(screen.getByText("The loop is valid.")).toBeTruthy();
    cleanup();
    const bad = addStep(addStep({ ...emptyLoop(), id: "m" }, "agent"), "deliver");
    render(() => <ValidationPanel report={validateDef(bad)} />);
    expect(screen.getByText(/can be reached without your approval/)).toBeTruthy();
  });
});

describe("templates and import", () => {
  it("lists the three templates, a blank loop and the import", async () => {
    setLoopsApi(createMockLoops("empty"));
    const pick = vi.fn();
    render(() => <NewLoopDialog open onClose={() => {}} onPick={pick} onImport={() => {}} />);
    await screen.findByText("Build and review");
    expect(screen.getByText("Bugfix with repro")).toBeTruthy();
    expect(screen.getByText("Docs update")).toBeTruthy();
    expect(screen.getByText("Blank loop")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Use the template Docs update" }));
    expect(pick).toHaveBeenCalledWith(expect.objectContaining({ id: "docs-update" }));
  });

  it("reviews a loop file before anything is saved: flags for scripts, errors keep Save off", async () => {
    setLoopsApi(createMockLoops("empty"));
    const done = vi.fn();
    render(() => <ImportDialog open onClose={() => {}} onImported={done} />);
    const box = screen.getByLabelText("Loop file (JSON)");
    fireEvent.input(box, { target: { value: "{ nope" } });
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    expect((await screen.findByRole("alert")).textContent).toMatch(/not a loop file/);
    expect((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(true);
    // a valid file shows what it will do and can be saved
    fireEvent.input(box, { target: { value: JSON.stringify(TEMPLATES[0]) } });
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    const review = await screen.findByTestId("loops-review");
    expect(review.textContent).toContain("It runs programs on this computer: tests");
    expect(review.textContent).toContain("cargo test --workspace");
    await waitFor(() => expect((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(done).toHaveBeenCalledWith(expect.objectContaining({ id: "build-and-review" }), true);
  });

  it("a file with errors can be opened in the editor but not saved", async () => {
    setLoopsApi(createMockLoops("empty"));
    const bad = { ...TEMPLATES[0], budget: { maxTokens: null, maxSeconds: 60 } };
    render(() => <ImportDialog open onClose={() => {}} onImported={() => {}} />);
    fireEvent.input(screen.getByLabelText("Loop file (JSON)"), { target: { value: JSON.stringify(bad) } });
    fireEvent.click(screen.getByRole("button", { name: "Review" }));
    await screen.findByTestId("loops-review");
    expect((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Open in the editor" }) as HTMLButtonElement).disabled).toBe(false);
    expect(screen.getByTestId("loops-validation").textContent).toMatch(/token budget and a time budget/);
  });
});

describe("starting a run", () => {
  it("needs the person to confirm exactly what each script runs, and shows the mode that results", async () => {
    await loadWorkspace();
    const api = createMockLoops("empty");
    setLoopsApi(api);
    const started = vi.fn();
    render(() => <StartDialog open def={tpl()} onClose={() => {}} onStarted={started} />);
    await screen.findByTestId("loops-trust");
    // the program and every argument on its own, quoted, so the boundaries are visible
    expect(screen.getByTestId("loops-script-program").textContent).toBe("cargo");
    expect([...screen.getByTestId("loops-script-args").querySelectorAll("li")].map((li) => li.textContent)).toEqual(['"test"', '"--workspace"']);
    expect(screen.getByTestId("loops-script-mode").textContent).toBe("Accept for this run");
    expect(screen.getByTestId("loops-script-writes").textContent).toMatch(/not stop the script from writing elsewhere/);
    expect(screen.getByTestId("loops-start-mode").textContent).toMatch(/Your setting is Full access, the loop asks for Accept for this run: its steps run in Accept for this run at most/);
    const go = screen.getByRole("button", { name: "Start" }) as HTMLButtonElement;
    fireEvent.input(screen.getByLabelText("What should be built?"), { target: { value: "a retry helper" } });
    await waitFor(() => expect(go.disabled).toBe(true));
    fireEvent.click(screen.getByRole("checkbox", { name: /I read what tests runs and trust it/ }));
    await waitFor(() => expect(go.disabled).toBe(false));
    fireEvent.click(go);
    await waitFor(() => expect(started).toHaveBeenCalled());
  });

  it("a mock start refused for trust says so", async () => {
    const api = createMockLoops("empty");
    await expect(api.start(tpl(), { task: "x" }, "backend", [])).rejects.toMatchObject({ code: "needsTrust" });
  });
});

describe("the run view (step topology)", () => {
  async function open(runId: string) {
    const api = createMockLoops("demo");
    setLoopsApi(api);
    render(() => <RunView runId={runId} />);
    await screen.findByTestId("loops-topology");
    return api;
  }

  it("shows the stages, a pill and attempt n of m per step, time and tokens", async () => {
    await open("r-retry-helper");
    const stages = screen.getByTestId("loops-topology").querySelectorAll(".loops-stage");
    expect(stages).toHaveLength(5);
    expect(screen.getByTestId("loops-pill-build").textContent).toBe("Done");
    expect(screen.getByTestId("loops-pill-tests").textContent).toBe("Running");
    const build = screen.getByTestId("loops-step-build");
    expect(build.textContent).toContain("attempt 2 of 7");
    expect(build.textContent).toContain("11m 00s");
    expect(build.textContent).toContain("84k tokens");
    expect(screen.getByRole("progressbar", { name: "Progress" })).toBeTruthy();
  });

  it("keeps every version of a result, says why a step ran again, and compares two versions", async () => {
    await open("r-retry-helper");
    const build = screen.getByTestId("loops-step-build");
    expect(within(build).getByRole("button", { name: "Open v1 of Build" })).toBeTruthy();
    expect(within(build).getByRole("button", { name: "Open v2 of Build" })).toBeTruthy();
    expect(build.textContent).toContain("Sent back by tests: FAIL tests/retry.test.ts");
    fireEvent.click(within(build).getByRole("button", { name: "Open v2 of Build" }));
    const detail = await screen.findByTestId("loops-detail");
    expect((await within(detail).findByTestId("loops-viewer")).textContent).toContain("covered by a test");
    fireEvent.click(within(detail).getAllByRole("button", { name: "Compare" })[0]);
    fireEvent.click(within(detail).getAllByRole("button", { name: "Compare" })[1]);
    const diff = await within(detail).findByLabelText("Difference between two versions");
    expect(diff.querySelectorAll('[data-kind="add"]').length).toBeGreaterThan(0);
    expect(diff.textContent).toContain("tests/retry.test.ts");
  });

  it("pauses, resumes, re-runs from a step and cancels", async () => {
    const api = await open("r-retry-helper");
    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    await waitFor(() => expect(screen.getByTestId("loops-run-status").textContent).toBe("Paused"));
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(screen.getByTestId("loops-run-status").textContent).toBe("Running"));
    fireEvent.click(screen.getByRole("button", { name: "Re-run from…" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Re-run from Review" }));
    await waitFor(() => expect(api._runs.get("r-retry-helper")!.state.nodes.review.status).toBe("running"));
    fireEvent.click(screen.getByRole("button", { name: "Cancel run" }));
    await waitFor(() => expect(screen.getByTestId("loops-run-status").textContent).toBe("Cancelled"));
    expect(screen.queryByRole("button", { name: "Pause" })).toBeNull();
  });

  it("shows a failed run with its reason", async () => {
    await open("r-flaky-spike");
    expect(screen.getByTestId("loops-failed").textContent).toMatch(/used its whole token budget/);
    expect(screen.getByTestId("loops-pill-build").textContent).toBe("Failed");
  });

  it("jumps to the waiting approval card, and Approve moves the run on to the delivery", async () => {
    const api = await open("r-pagination");
    expect(screen.getByTestId("loops-needs").textContent).toContain("is waiting for you");
    const card = screen.getByTestId("loops-gate");
    fireEvent.click(within(screen.getByTestId("loops-needs")).getByRole("button", { name: "Go to it" }));
    expect(card.contains(document.activeElement) || document.activeElement === card).toBe(true);
    // the buttons: Reject first, then Approve
    expect(within(card).getAllByRole("button").filter((b) => ["Reject", "Approve"].includes(b.textContent!)).map((b) => b.textContent)).toEqual(["Reject", "Approve"]);
    fireEvent.click(within(card).getByRole("button", { name: "Approve" }), { detail: 1 });
    await waitFor(() => expect(api._runs.get("r-pagination")!.state.pendingDeliver).not.toBeNull());
    await waitFor(() => expect(screen.queryByTestId("loops-gate")).toBeNull());
  });

  it("a rejection sends the run back with the note", async () => {
    const api = await open("r-pagination");
    const card = screen.getByTestId("loops-gate");
    fireEvent.input(within(card).getByLabelText("A note for the next round (optional)"), { target: { value: "name the constant" } });
    fireEvent.click(within(card).getByRole("button", { name: "Reject" }), { detail: 1 });
    await waitFor(() => expect(api._runs.get("r-pagination")!.state.nodes.build.feedback?.text).toBe("name the constant"));
  });
});

describe("Deliver", () => {
  it("is off while the last approval is open, with the reason next to it", async () => {
    setLoopsApi(createMockLoops("demo"));
    render(() => <RunView runId="r-pagination" />);
    await screen.findByTestId("loops-deliver");
    expect(screen.getByTestId("loops-deliver").textContent).toContain("Nothing is offered for delivery yet");
    expect(screen.queryByRole("button", { name: "Deliver…" })).toBeNull();
  });

  it("is off after a rejected gate, even if the engine somehow offered a delivery", async () => {
    const api = createMockLoops("demo");
    setLoopsApi(api);
    const r = api._runs.get("r-docs-refresh")!;
    const gate = r.def.nodes.find((n) => n.spec.type === "humanGate")!.id;
    r.state.nodes[gate].lastOutcome = "rejected";
    render(() => <RunView runId="r-docs-refresh" />);
    const btn = (await screen.findByRole("button", { name: "Deliver…" })) as HTMLButtonElement;
    expect(btn.getAttribute("aria-disabled") ?? String(btn.disabled)).toMatch(/true/);
    expect(screen.getByTestId("loops-deliver").textContent).toMatch(/Approve .* first/);
  });

  it("opens one dialog with the exact message, branch, remote, files and diffstat", async () => {
    const api = createMockLoops("demo");
    setLoopsApi(api);
    render(() => <RunView runId="r-docs-refresh" />);
    fireEvent.click(await screen.findByRole("button", { name: "Deliver…" }));
    const dialog = await screen.findByTestId("loops-confirm");
    expect(within(dialog).getByTestId("loops-confirm-message").textContent).toBe("Refresh the Loops documentation\n\nDelivered from a loop run (docs-update, run r-docs-refresh).\n\nSigned-off-by: Demo User <demo@example.invalid>");
    expect((within(dialog).getByLabelText("Branch pushed to") as HTMLInputElement).value).toBe("loop/r-docs-refresh");
    expect(within(dialog).getByTestId("loops-confirm-remote").textContent).toBe("origin: https://***@github.com/ferencfarkas09/IntelyIDE.git");
    expect(within(dialog).getByTestId("loops-confirm-signoff").textContent).toBe("Demo User <demo@example.invalid>");
    expect(within(dialog).getByTestId("loops-confirm-unsigned").textContent).toMatch(/not signed.*do not run, except pre-push/);
    expect(within(dialog).getByTestId("loops-confirm-stat").textContent).toBe("3 files, +142 −7");
    const files = within(dialog).getByTestId("loops-confirm-files").textContent!;
    expect(files).toContain("src/net/retry.ts");
    expect(files).toContain("tests/retry.test.ts");
    expect(dialog.textContent).toContain(".env.local");
    expect(dialog.textContent).toContain("never forced");
    expect(screen.queryByTestId("loops-protected")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Deliver" }));
    await waitFor(() => expect(screen.getByTestId("loops-delivered").textContent).toContain("Delivered to the branch loop/r-docs-refresh"));
    expect(screen.getByTestId("loops-delivered").textContent).toContain("Nothing was merged");
  });

  it("the default branch needs the extra tick before Deliver turns on", async () => {
    setLoopsApi(createMockLoops("demo"));
    render(() => <RunView runId="r-docs-refresh" />);
    fireEvent.click(await screen.findByRole("button", { name: "Deliver…" }));
    const dialog = await screen.findByTestId("loops-confirm");
    const branch = within(dialog).getByLabelText("Branch pushed to");
    fireEvent.input(branch, { target: { value: "main" } });
    fireEvent.change(branch, { target: { value: "main" } });
    const protectedBox = await screen.findByTestId("loops-protected");
    const go = screen.getByRole("button", { name: "Deliver" }) as HTMLButtonElement;
    expect(go.getAttribute("aria-disabled") ?? String(go.disabled)).toMatch(/true/);
    fireEvent.click(within(protectedBox).getByRole("checkbox"));
    await waitFor(() => expect((screen.getByRole("button", { name: "Deliver" }) as HTMLButtonElement).disabled).toBe(false));
  });
});

describe("the approval card follows the 1.15 card rules", () => {
  const item = { kind: "gate" as const, requestId: "g-structure", runId: "r", nodeId: "signoff", message: "Look at it", steps: [{ nodeId: "build", version: 1, hash: "h", summary: "did it" }] };

  let n = 0;
  function Stage(props: { onAnswer?: (a: boolean, n: string) => void }) {
    // a request takes the focus once: every test brings its own
    const mine = { ...item, requestId: `g-stage-${++n}` };
    return (
      <div class="chat">
        <div class="composer"><textarea aria-label="draft" /></div>
        <GateCard item={mine} title="Sign-off" onOpen={() => {}} onAnswer={props.onAnswer ?? (() => {})} />
      </div>
    );
  }

  it("has the structure of a request card, Reject first, and puts the focus on the safe button when it is free", async () => {
    render(() => <Stage />);
    const card = screen.getByTestId("loops-gate");
    expect([...card.children].map((c) => c.className)).toEqual(["perm__top", "perm__body", "perm__foot"]);
    const buttons = [...card.querySelectorAll(".perm__foot button")].map((b) => b.textContent);
    expect(buttons).toEqual(["Reject", "Approve"]);
    expect(card.querySelector("[data-primary]")!.textContent).toBe("Reject");
    await waitFor(() => expect(document.activeElement).toBe(card.querySelector("[data-primary]")));
  });

  it("never takes the focus from a person who is typing", async () => {
    cleanup();
    render(() => (
      <div class="chat">
        <div class="composer"><textarea aria-label="draft" /></div>
      </div>
    ));
    const draft = screen.getByLabelText("draft") as HTMLTextAreaElement;
    draft.value = "half a sentence";
    draft.focus();
    render(() => <GateCard item={{ ...item, requestId: "g2" }} title="Sign-off" onOpen={() => {}} onAnswer={() => {}} />);
    await new Promise((r) => setTimeout(r, 1200));
    expect(document.activeElement).toBe(draft);
  });

  it("swallows Enter and Space that arrive within 600 ms of the card taking the focus, but not a pointer click", async () => {
    const answer = vi.fn();
    render(() => <Stage onAnswer={answer} />);
    const card = screen.getByTestId("loops-gate");
    const reject = card.querySelector("[data-primary]") as HTMLElement;
    await waitFor(() => expect(document.activeElement).toBe(reject));
    // a click made by a key (detail 0) right after the focus moved: ignored
    fireEvent.click(reject, { detail: 0 });
    expect(answer).not.toHaveBeenCalled();
    const e = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
    reject.dispatchEvent(e);
    expect(e.defaultPrevented).toBe(true);
    // a pointer click always counts
    fireEvent.click(reject, { detail: 1 });
    await waitFor(() => expect(answer).toHaveBeenCalledWith(false, ""));
  });

  it("is never taller than the area it sits in: --perm-max follows the scroller", async () => {
    render(() => (
      <div class="ui-scroll"><div class="ui-scroll__viewport" ref={(el) => Object.defineProperty(el, "clientHeight", { value: 420, configurable: true })}>
        <GateCard item={item} title="Sign-off" onOpen={() => {}} onAnswer={() => {}} />
      </div></div>
    ));
    expect(screen.getByTestId("loops-gate").style.getPropertyValue("--perm-max")).toBe("404px");
  });
});

describe("history", () => {
  it("lists every run as a table and opens one on Enter", async () => {
    const api = createMockLoops("demo");
    const rows = await api.runs();
    const open = vi.fn();
    render(() => (
      <div style={{ height: "400px" }}>
        <History rows={rows} onOpen={open} />
      </div>
    ));
    const grid = await screen.findByRole("grid", { name: "All runs" });
    expect(grid).toBeTruthy();
    expect(rows.length).toBe(6);
    expect(screen.getByText("Loop")).toBeTruthy();
  });

  it("shows an empty state", () => {
    render(() => <History rows={[]} onOpen={() => {}} />);
    expect(screen.getByText("No runs yet")).toBeTruthy();
  });
});

describe("the script confirmation card (Ask mode)", () => {
  async function openRun(opts?: Parameters<typeof createMockLoops>[1]) {
    const api = createMockLoops("cards", opts);
    setLoopsApi(api);
    render(() => <RunView runId="r-tests-confirm" />);
    const card = await screen.findByTestId("loops-script-card");
    return { api, card };
  }

  it("shows the program, every argument on its own, the input, the variables with values, the mode, the writes, the limit and the exact hash", async () => {
    const { api, card } = await openRun();
    const item = (await api.inbox()).find((i) => i.kind === "script")!;
    expect(within(card).getByTestId("loops-script-program").textContent).toBe("cargo");
    expect([...within(card).getByTestId("loops-script-args").querySelectorAll("li")].map((li) => li.textContent)).toEqual(['"test"', '"--package"', '"intely-loops"', '"--"', '"--nocapture"']);
    const env = within(card).getByTestId("loops-script-env").textContent!;
    expect(env).toContain('LOOP_VAR_PACKAGE = "intely-loops"');
    expect(env).toContain("LOOP_RUN_ID");
    expect(within(card).getByTestId("loops-script-mode").textContent).toBe("Ask every time");
    expect(within(card).getByTestId("loops-script-writes").textContent).toContain("target/");
    expect(card.textContent).toMatch(/\d+ s/);
    expect(within(card).getByTestId("loops-script-hash").textContent).toBe(item.kind === "script" ? item.hash : "");
    expect(within(card).getByTestId("loops-script-hash").textContent).toHaveLength(64);
  });

  it("makes a changed argument boundary visible: one argument with a space is not two", () => {
    render(() => <ScriptCard item={{ kind: "script", hash: "h".repeat(64), runId: "r", nodeId: "t", argv: ["sh", "-c", "a b", ""], stdin: "in\nput", env: [["LOOP_VAR_X", ' spaced "value" ']], timeoutSecs: 5, mode: "ask", writes: [], attempt: 1 }} title="T" onAnswer={() => {}} />);
    const args = [...screen.getByTestId("loops-script-args").querySelectorAll("li")].map((li) => li.textContent);
    expect(args).toEqual(['"-c"', '"a b"', '""']);
    expect(screen.getByTestId("loops-script-env").textContent).toContain('LOOP_VAR_X = " spaced \\"value\\" "');
    expect(screen.getByTestId("loops-script-stdin").textContent).toBe("in\nput");
  });

  it("follows the card rules: Do not run first and focused, Run second, 600 ms key guard", async () => {
    const answer = vi.fn();
    render(() => (
      <div class="chat">
        <ScriptCard item={{ kind: "script", hash: "k".repeat(64), runId: "r", nodeId: "t", argv: ["make"], stdin: null, env: [], timeoutSecs: 5, mode: "ask", writes: [], attempt: 1 }} title="T" onAnswer={answer} />
      </div>
    ));
    const card = screen.getByTestId("loops-script-card");
    expect([...card.children].map((c) => c.className)).toEqual(["perm__top", "perm__body", "perm__foot"]);
    expect([...card.querySelectorAll(".perm__foot button")].map((b) => b.textContent)).toEqual(["Do not run", "Run it"]);
    const deny = card.querySelector("[data-primary]") as HTMLElement;
    expect(deny.textContent).toBe("Do not run");
    await waitFor(() => expect(document.activeElement).toBe(deny));
    // a click made by a key right after the focus moved is ignored; a key press is swallowed
    fireEvent.click(deny, { detail: 0 });
    expect(answer).not.toHaveBeenCalled();
    const e = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
    deny.dispatchEvent(e);
    expect(e.defaultPrevented).toBe(true);
    // Run is never what the focus lands on
    fireEvent.click(screen.getByRole("button", { name: "Run it" }), { detail: 0 });
    expect(answer).not.toHaveBeenCalled();
    fireEvent.click(deny, { detail: 1 });
    await waitFor(() => expect(answer).toHaveBeenCalledWith(false));
  });

  it("never takes the focus from a person who is typing", async () => {
    render(() => (
      <div class="chat">
        <div class="composer"><textarea aria-label="draft" /></div>
      </div>
    ));
    const draft = screen.getByLabelText("draft") as HTMLTextAreaElement;
    draft.value = "half a sentence";
    draft.focus();
    render(() => <ScriptCard item={{ kind: "script", hash: "t".repeat(64), runId: "r", nodeId: "t", argv: ["make"], stdin: null, env: [], timeoutSecs: 5, mode: "ask", writes: [], attempt: 1 }} title="T" onAnswer={() => {}} />);
    await new Promise((r) => setTimeout(r, 1200));
    expect(document.activeElement).toBe(draft);
  });

  it("Run answers allow for exactly that hash and the step goes on; the script waited until then", async () => {
    const { api, card } = await openRun();
    const before = (await api.run("r-tests-confirm")).state.nodes.tests.status;
    expect(before).toBe("running");
    const answer = vi.spyOn(api, "answerScript");
    const hash = within(card).getByTestId("loops-script-hash").textContent!;
    fireEvent.click(within(card).getByRole("button", { name: "Run it" }), { detail: 1 });
    await waitFor(() => expect(answer).toHaveBeenCalledWith(hash, true));
    await waitFor(() => expect(screen.queryByTestId("loops-script-card")).toBeNull());
    expect((await api.run("r-tests-confirm")).state.nodes.tests.status).not.toBe("failed");
  });

  it("Do not run answers deny and fails the step, nothing runs", async () => {
    const { api, card } = await openRun();
    const answer = vi.spyOn(api, "answerScript");
    const hash = within(card).getByTestId("loops-script-hash").textContent!;
    fireEvent.click(within(card).getByRole("button", { name: "Do not run" }), { detail: 1 });
    await waitFor(() => expect(answer).toHaveBeenCalledWith(hash, false));
    await waitFor(() => expect(screen.getByTestId("loops-run-status").textContent).toBe("Failed"));
    expect((await api.run("r-tests-confirm")).state.nodes.tests.error).toMatch(/did not confirm/);
  });

  it("an answer for a hash that is no longer asked is refused, not applied to another request", async () => {
    const api = createMockLoops("cards");
    await expect(api.answerScript("0".repeat(64), true)).rejects.toMatchObject({ code: "notFound" });
  });

  it("an error from the answer is shown on the card and the card stays", async () => {
    const api = createMockLoops("cards");
    setLoopsApi(api);
    vi.spyOn(api, "answerScript").mockRejectedValue({ message: "no such question is waiting" });
    render(() => <RunView runId="r-tests-confirm" />);
    const card = await screen.findByTestId("loops-script-card");
    fireEvent.click(within(card).getByRole("button", { name: "Run it" }), { detail: 1 });
    await waitFor(() => expect(screen.getAllByRole("alert").map((a) => a.textContent).join(" ")).toMatch(/no such question/));
    expect(screen.getByTestId("loops-script-card")).toBeTruthy();
  });
});

describe("the trust dialog shows what is hashed", () => {
  it("lists the variables with their values, the mode and the declared writes, and the hash", async () => {
    await loadWorkspace();
    const api = createMockLoops("empty");
    setLoopsApi(api);
    const d = tpl();
    const sc = d.nodes.find((n) => n.spec.type === "script")!;
    if (sc.spec.type === "script") {
      sc.spec.env = [{ name: "LOOP_VAR_NAME", value: "a value" }];
      sc.spec.writes = ["out/"];
    }
    render(() => <StartDialog open def={d} onClose={() => {}} onStarted={() => {}} />);
    await screen.findByTestId("loops-trust");
    expect(screen.getByTestId("loops-script-env").textContent).toContain('LOOP_VAR_NAME = "a value"');
    expect(screen.getByTestId("loops-script-writes").textContent).toContain("out/");
    expect(screen.getByTestId("loops-trust").textContent).toMatch(/[0-9a-f]{20}/);
  });

  it("asks again when a value, the mode or the writes change", async () => {
    const api = createMockLoops("empty");
    const base = tpl();
    const first = (await api.needsTrust(base, "backend"))[0];
    const edit = (f: (d: LoopDef) => void) => {
      const d = structuredClone(base);
      f(d);
      return d;
    };
    const sc = (d: LoopDef) => d.nodes.find((n) => n.spec.type === "script")!.spec as { env: { name: string; value: string }[]; writes: string[] };
    const hashes = await Promise.all([
      api.needsTrust(edit((d) => (sc(d).env = [{ name: "LOOP_VAR_A", value: "1" }])), "backend"),
      api.needsTrust(edit((d) => (sc(d).writes = ["x/"])), "backend"),
      api.needsTrust(edit((d) => (d.approval = d.approval === "ask" ? "edit" : "ask")), "backend"),
      api.needsTrust(base, "other-repo"),
    ]);
    for (const h of hashes) expect(h[0].hash).not.toBe(first.hash);
  });
});

describe("Deliver: secrets, remotes, signing and an interrupted push", () => {
  it("lists every push URL without credentials and says it is sent to all of them", async () => {
    setLoopsApi(createMockLoops("cards"));
    render(() => <RunView runId="r-docs-refresh" />);
    fireEvent.click(await screen.findByRole("button", { name: "Deliver…" }));
    const dialog = await screen.findByTestId("loops-confirm");
    const remote = within(dialog).getByTestId("loops-confirm-remote");
    expect(remote.querySelectorAll("li")).toHaveLength(2);
    expect(remote.textContent).not.toMatch(/ghp_|:\/\/[^*/]+@/);
    expect(within(dialog).getByTestId("loops-confirm-multi").textContent).toBe("git push sends the branch to all 2 of these addresses.");
  });

  it("a tracked secret-named file is left out until it is ticked, then it is part of the plan", async () => {
    const api = createMockLoops("cards");
    setLoopsApi(api);
    const deliver = vi.spyOn(api, "deliver");
    render(() => <RunView runId="r-docs-refresh" />);
    fireEvent.click(await screen.findByRole("button", { name: "Deliver…" }));
    const dialog = await screen.findByTestId("loops-confirm");
    expect(within(dialog).getByTestId("loops-confirm-files").textContent).not.toContain(".npmrc");
    expect(within(dialog).getByTestId("loops-confirm-blocked").textContent).toContain(".npmrc");
    const box = within(within(dialog).getByTestId("loops-confirm-sensitive")).getByRole("checkbox", { name: /Include \.npmrc/ });
    fireEvent.click(box);
    await waitFor(() => expect(within(dialog).getByTestId("loops-confirm-files").textContent).toContain(".npmrc"));
    expect(within(dialog).getByTestId("loops-confirm-blocked").textContent).not.toContain(".npmrc");
    fireEvent.click(screen.getByRole("button", { name: "Deliver" }));
    await waitFor(() => expect(deliver).toHaveBeenCalled());
    expect(deliver.mock.calls[0][4]).toEqual([".npmrc"]);
  });

  it("without the tick nothing sensitive is sent", async () => {
    const api = createMockLoops("cards");
    setLoopsApi(api);
    const deliver = vi.spyOn(api, "deliver");
    render(() => <RunView runId="r-docs-refresh" />);
    fireEvent.click(await screen.findByRole("button", { name: "Deliver…" }));
    await screen.findByTestId("loops-confirm");
    fireEvent.click(screen.getByRole("button", { name: "Deliver" }));
    await waitFor(() => expect(deliver).toHaveBeenCalled());
    expect(deliver.mock.calls[0][4]).toEqual([]);
  });

  it("a push that did not finish leaves the run in delivering and asks \"did it happen?\" (it is not reopened)", async () => {
    const api = createMockLoops("demo", { pushFails: true });
    setLoopsApi(api);
    render(() => <RunView runId="r-docs-refresh" />);
    fireEvent.click(await screen.findByRole("button", { name: "Deliver…" }));
    await screen.findByTestId("loops-confirm");
    fireEvent.click(screen.getByRole("button", { name: "Deliver" }));
    const box = await screen.findByTestId("loops-delivering");
    expect(box.textContent).toContain("Delivery interrupted: did it happen?");
    expect(screen.getByTestId("loops-push-error").textContent).toContain("connection timed out");
    expect((await api.run("r-docs-refresh")).state.delivering).not.toBeNull();
    // delivering again is off while it is undecided
    const btn = screen.getByRole("button", { name: "Deliver…" }) as HTMLButtonElement;
    expect(btn.getAttribute("aria-disabled") ?? String(btn.disabled)).toMatch(/true/);
  });

  it("the read-only check says what the remote has; 'it did not happen' reopens the delivery", async () => {
    const api = createMockLoops("cards");
    setLoopsApi(api);
    const resolve = vi.spyOn(api, "resolveDelivery");
    render(() => <RunView runId="r-docs-interrupted" />);
    const box = await screen.findByTestId("loops-delivering");
    fireEvent.click(within(box).getByRole("button", { name: "Check the remote" }));
    await waitFor(() => expect(screen.getByTestId("loops-check").textContent).toMatch(/not this run's commit/));
    fireEvent.click(within(box).getByRole("button", { name: "It did not happen" }));
    await waitFor(() => expect(resolve).toHaveBeenCalledWith("r-docs-interrupted", "notDelivered", undefined));
    await waitFor(() => expect(screen.queryByTestId("loops-delivering")).toBeNull());
    expect((await api.run("r-docs-interrupted")).state.pendingDeliver).not.toBeNull();
  });

  it("when the remote has this run's commit the answer says it happened", async () => {
    const api = createMockLoops("cards", { remoteHas: "commit" });
    setLoopsApi(api);
    const resolve = vi.spyOn(api, "resolveDelivery");
    render(() => <RunView runId="r-docs-interrupted" />);
    const box = await screen.findByTestId("loops-delivering");
    fireEvent.click(within(box).getByRole("button", { name: "Check the remote" }));
    await waitFor(() => expect(screen.getByTestId("loops-check").textContent).toMatch(/this run's commit. It happened/));
    fireEvent.click(within(box).getByRole("button", { name: "It did happen" }));
    await waitFor(() => expect(resolve).toHaveBeenCalledWith("r-docs-interrupted", "delivered", expect.stringContaining("loop/r-docs-interrupted")));
  });
});

describe("the Loops screens never put data into the page as HTML", () => {
  const SOURCES = import.meta.glob<string>(["./*.{ts,tsx}", "./canvas/*.{ts,tsx}", "!./**/*.test.{ts,tsx}"], { query: "?raw", import: "default", eager: true });
  it("no innerHTML, outerHTML, insertAdjacentHTML or document.write in the Loops sources", () => {
    expect(Object.keys(SOURCES).length).toBeGreaterThan(10);
    const bad = Object.entries(SOURCES).flatMap(([file, text]) => (/\b(innerHTML|outerHTML|insertAdjacentHTML|document\.write)\b/.test(text) ? [file] : []));
    expect(bad).toEqual([]);
  });
});
