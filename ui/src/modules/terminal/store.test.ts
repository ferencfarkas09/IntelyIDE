import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ipc } from "../../ipc";
import { activeToolWindow, resetRail } from "../../platform/rail";
import type { TermView } from "./view";

const views: ReturnType<typeof fakeView>[] = [];

function fakeView() {
  const written: string[] = [];
  const host = document.createElement("div");
  return {
    written,
    host,
    term: { cols: 100, rows: 30 },
    write: (d: string) => void written.push(d),
    attach: vi.fn(),
    detach: vi.fn(),
    fit: vi.fn(),
    focus: vi.fn(),
    setWebgl: vi.fn(async () => {}),
    setTheme: vi.fn(),
    dispose: vi.fn(),
  };
}

vi.mock("./view", () => ({
  createView: vi.fn(async () => {
    const v = fakeView();
    views.push(v);
    return v as unknown as TermView;
  }),
}));

const store = await import("./store");
const flush = () => new Promise((r) => setTimeout(r, 0));

beforeEach(() => (views.length = 0));
afterEach(() => {
  store.resetTerminals();
  resetRail();
  localStorage.clear();
});

describe("terminal store", () => {
  it("opens a terminal, names it after its directory, shows the panel and delivers the first output", async () => {
    const id = await store.openTerminal({ cwd: "/work/demo" });
    expect(store.terminals().map((t) => [t.id, t.title, t.cwd])).toEqual([[id, "demo", "/work/demo"]]);
    expect(store.activeTerminalId()).toBe(id);
    expect(activeToolWindow("bottom")).toBe("terminal");
    // The mock shell prints its banner right away, before open() resolved: it must not be lost.
    expect(views[0].written.join("")).toContain("mock shell");
  });

  it("numbers terminals that share a name", async () => {
    await store.openTerminal({ cwd: "/work/demo" });
    await store.openTerminal({ cwd: "/work/demo" });
    expect(store.terminals().map((t) => t.title)).toEqual(["demo", "demo 2"]);
  });

  it("routes typed input to the shell and echoes the output into the view", async () => {
    const id = (await store.openTerminal({ cwd: "/work/demo" }))!;
    await ipc.term.write(id, "echo hi\r");
    await flush();
    expect(views[0].written.join("")).toContain("hi\r\n");
  });

  it("marks a terminal whose shell exited and keeps its tab", async () => {
    const id = (await store.openTerminal({ cwd: "/work/demo" }))!;
    await ipc.term.write(id, "exit 3\r");
    await flush();
    expect(store.terminals()[0].exit).toEqual({ code: 3 });
    expect(views[0].written.join("")).toContain("[process exited with code 3]");
  });

  it("closes a terminal: disposes the view, activates a neighbour and hides the panel after the last one", async () => {
    const a = (await store.openTerminal({ cwd: "/work/a" }))!;
    const b = (await store.openTerminal({ cwd: "/work/b" }))!;
    expect(store.activeTerminalId()).toBe(b);
    store.closeTerminal(b);
    expect(views[1].dispose).toHaveBeenCalled();
    expect(store.activeTerminalId()).toBe(a);
    expect(activeToolWindow("bottom")).toBe("terminal");
    store.closeTerminal(a);
    expect(store.terminals()).toEqual([]);
    expect(activeToolWindow("bottom")).toBeNull();
  });

  it("cycles through the tabs", async () => {
    const a = (await store.openTerminal({ cwd: "/work/a" }))!;
    const b = (await store.openTerminal({ cwd: "/work/b" }))!;
    store.cycleTerminal(1);
    expect(store.activeTerminalId()).toBe(a);
    store.cycleTerminal(-1);
    expect(store.activeTerminalId()).toBe(b);
  });

  it("reports a refused terminal instead of opening a tab", async () => {
    const open = vi.spyOn(ipc.term, "open").mockRejectedValueOnce({ code: "testJail", message: "outside the fixture root" });
    expect(await store.openTerminal({ cwd: "/real/repo" })).toBeUndefined();
    expect(store.terminals()).toEqual([]);
    expect(views[0].dispose).toHaveBeenCalled();
    open.mockRestore();
  });
});

describe("a command put at the prompt", () => {
  const sent = async (command: string, bracketed: boolean) => {
    const write = vi.spyOn(ipc.term, "write").mockResolvedValue(undefined as never);
    const going = store.prefillTerminal({ cwd: "/work/demo" }, command, bracketed ? 1000 : 60);
    await flush();
    if (bracketed) Object.assign(views[0].term, { modes: { bracketedPasteMode: true } });
    const result = await going;
    const out = write.mock.calls.map((c) => c[1]);
    write.mockRestore();
    return { result, out };
  };

  it("is pasted as one piece once the shell takes a paste, and never with an Enter of its own", async () => {
    expect(await sent("python3 - <<'E'\nprint(1)\nE\n\n", true)).toEqual({ result: "typed", out: ["\x1b[200~python3 - <<'E'\rprint(1)\rE\x1b[201~"] });
  });

  it("is typed without an Enter into a shell with no bracketed paste, when it is one short line", async () => {
    expect(await sent("npm test\n", false)).toEqual({ result: "typed", out: ["npm test"] });
  });

  it("is left to the clipboard when typing it could run something at once", async () => {
    expect(await sent("echo a\necho b", false)).toEqual({ result: "paste", out: [] });
    expect(await sent("echo a\tb", false)).toEqual({ result: "paste", out: [] });
  });

  it("with a control character is never typed: it could end the paste and run the rest", async () => {
    for (const bad of ["echo a\x1b[201~\rrm x", "echo a\rrm x", "echo \x03 x", "echo \x9b201~"]) expect(await sent(bad, true)).toEqual({ result: "paste", out: [] });
  });
});
