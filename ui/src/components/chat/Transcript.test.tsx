import { cleanup, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emptyView, markPermissionAnswered, reduceEvents } from "../../store/agent-reducer";
import type { AgentEvent } from "../../store/agent-types";
import { installDomStubs } from "../../store/testing-u2";
import { ipc } from "../../ipc";
import { REVEAL_EVENT } from "./Cards";
import { Transcript } from "./Transcript";
import { setToolActivity } from "../../store/toolActivity";

installDomStubs();
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const ev = (seq: number, p: object) => ({ agentId: "a1", seq, ts: seq, provider: "claude", ...p }) as AgentEvent;
const view = (extra: object[] = []) =>
  reduceEvents(emptyView("a1"), [ev(1, { kind: "user.message", messageId: "u", text: "hi" }), ...extra.map((p, i) => ev(i + 2, p))]);

/** jsdom has no layout: give the scroller a height and a settable scrollTop. */
async function scroller(): Promise<HTMLElement> {
  const log = await screen.findByRole("log");
  let top = 0;
  Object.defineProperties(log, { scrollHeight: { value: 5000, configurable: true }, clientHeight: { value: 400, configurable: true }, scrollTop: { get: () => top, set: (v: number) => void (top = v), configurable: true } });
  await new Promise((r) => setTimeout(r, 0));
  return log;
}
const jump = () => screen.queryByRole("button", { name: /Jump to/ });
/** Animation frames that only run when the test says so, in the order they were requested. */
function manualFrames() {
  let next = 1;
  const queue = new Map<number, FrameRequestCallback>();
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => (queue.set(next, cb), next++));
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void queue.delete(id));
  return {
    flush() {
      for (let guard = 0; queue.size && guard < 100; guard++) {
        const [id, cb] = queue.entries().next().value!;
        queue.delete(id);
        cb(0);
      }
    },
  };
}
const frame = () => new Promise((r) => requestAnimationFrame(() => r(null)));

describe("<Transcript> follow mode", () => {
  it("does not let a layout-driven scroll event switch following off", async () => {
    render(() => <Transcript agentId="a1" view={view()} />);
    const log = await scroller();
    log.scrollTop = 100;
    fireEvent.scroll(log);
    await frame();
    expect(jump()).toBeNull();
  });

  it("pauses on a wheel up and resumes once the bottom is reached again", async () => {
    render(() => <Transcript agentId="a1" view={view()} />);
    const log = await scroller();
    log.scrollTop = 100;
    log.dispatchEvent(new WheelEvent("wheel", { deltaY: -40 }));
    await waitFor(() => expect(jump()).toBeTruthy());
    expect(jump()!.getAttribute("aria-label")).toBe("Jump to latest");
    log.scrollTop = 4560;
    fireEvent.scroll(log);
    await waitFor(() => expect(jump()).toBeNull());
  });

  it("never lets a pin queued by the stream undo a scroll the user has just started", async () => {
    const [v, setV] = createSignal(view());
    let seq = 10;
    const stream = () => setV((cur) => reduceEvents(cur, [ev(++seq, { kind: "user.message", messageId: `m${seq}`, text: "more" })]));
    render(() => <Transcript agentId="a1" view={v()} />);
    const log = await scroller();
    const frames = manualFrames();
    frames.flush();
    log.scrollTop = 4600;
    fireEvent.scroll(log);

    // The stream queues a pin; the user wheels up in the same frame; the stream delivers once more before the frame runs.
    stream();
    log.scrollTop = 100;
    log.dispatchEvent(new WheelEvent("wheel", { deltaY: -40 }));
    stream();
    frames.flush();

    expect(log.scrollTop).toBe(100);
    expect(jump()).toBeTruthy();
    // And following still works for a reader who is at the bottom.
    log.scrollTop = 4600;
    fireEvent.scroll(log);
    stream();
    frames.flush();
    expect(log.scrollTop).toBe(5000);
    expect(jump()).toBeNull();
  });

  it("does not pull a slow scroll up back to the end while the answer streams", async () => {
    const [v, setV] = createSignal(view());
    let seq = 10;
    const stream = () => setV((cur) => reduceEvents(cur, [ev(++seq, { kind: "user.message", messageId: `m${seq}`, text: "more" })]));
    render(() => <Transcript agentId="a1" view={v()} />);
    const log = await scroller();
    const frames = manualFrames();
    frames.flush();
    log.scrollTop = 4600;
    fireEvent.scroll(log);

    // A few pixels up: still inside the margin that counts as "at the bottom" for a scroll that is not going up.
    log.scrollTop = 4560;
    log.dispatchEvent(new WheelEvent("wheel", { deltaY: -40 }));
    fireEvent.scroll(log);
    frames.flush();
    stream();
    frames.flush();
    expect(log.scrollTop).toBe(4560);
    expect(jump()).toBeTruthy();

    // Scrolling back down into the margin picks following up again.
    log.scrollTop = 4590;
    fireEvent.scroll(log);
    stream();
    frames.flush();
    expect(log.scrollTop).toBe(5000);
    expect(jump()).toBeNull();
  });

  it("holds the pin until the release has looked at the scroll position, whichever frame was queued first", async () => {
    const [v, setV] = createSignal(view());
    let seq = 10;
    render(() => <Transcript agentId="a1" view={v()} />);
    const log = await scroller();
    const frames = manualFrames();
    frames.flush();
    log.scrollTop = 4600;
    fireEvent.scroll(log);

    // Wheel first, then the stream: the pin is queued AFTER the release frame, and used to run after it, unconditionally.
    log.scrollTop = 100;
    log.dispatchEvent(new WheelEvent("wheel", { deltaY: -40 }));
    setV((cur) => reduceEvents(cur, [ev(++seq, { kind: "user.message", messageId: `m${seq}`, text: "more" })]));
    frames.flush();
    expect(log.scrollTop).toBe(100);
    await waitFor(() => expect(jump()).toBeTruthy());
  });

  it("does not pin on a layout resize between the wheel and the release frame", async () => {
    const observers: { cb: () => void; target?: Element }[] = [];
    const original = globalThis.ResizeObserver;
    globalThis.ResizeObserver = class {
      private entry: { cb: () => void; target?: Element };
      constructor(cb: () => void) {
        this.entry = { cb };
        observers.push(this.entry);
      }
      observe(target: Element) {
        this.entry.target = target;
      }
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
    try {
      render(() => <Transcript agentId="a1" view={view()} />);
      const log = await scroller();
      const frames = manualFrames();
      frames.flush();
      log.scrollTop = 4600;
      fireEvent.scroll(log);
      log.scrollTop = 100;
      log.dispatchEvent(new WheelEvent("wheel", { deltaY: -40 }));
      // A row measured itself and the content grew: that is layout, but it used to scroll to the bottom before the release frame ran.
      // Every observer on the content, whichever component made it (the scroll area has one too).
      const onContent = observers.filter((o) => o.target === log.firstElementChild);
      expect(onContent.length).toBeGreaterThan(0);
      onContent.forEach((o) => o.cb());
      expect(log.scrollTop).toBe(100);
      frames.flush();
      expect(log.scrollTop).toBe(100);
      expect(jump()).toBeTruthy();
    } finally {
      globalThis.ResizeObserver = original;
    }
  });

  it("pauses when the scrollbar is dragged", async () => {
    render(() => <Transcript agentId="a1" view={view()} />);
    const log = await scroller();
    log.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    log.scrollTop = 200;
    fireEvent.scroll(log);
    expect(jump()).toBeTruthy();
    window.dispatchEvent(new PointerEvent("pointerup"));
  });

  it("points the jump button at a pending request and keeps the listener silent", async () => {
    const v = view([{ kind: "permission.request", reqId: "p", toolId: "t", intent: { class: "exec", summary: "Run ls" }, options: ["allowOnce", "deny"] }]);
    render(() => <Transcript agentId="a1" view={v} />);
    const log = await scroller();
    expect(log.getAttribute("aria-live")).toBe("off");
    log.scrollTop = 100;
    log.dispatchEvent(new WheelEvent("wheel", { deltaY: -40 }));
    await waitFor(() => expect(jump()?.getAttribute("aria-label")).toBe("Jump to request"));
  });

  it("drops the turn marker that repeats an error banner", () => {
    const v = view([
      { kind: "error", class: "network", message: "reset", retryable: true },
      { kind: "turn.end", stopReason: "error" },
    ]);
    render(() => <Transcript agentId="a1" view={v} />);
    expect(screen.queryByText("This turn ended with an error.")).toBeNull();
  });
});

describe("<Transcript> measuring", () => {
  /** A ResizeObserver whose callbacks the test fires by hand (every observer of the element, with a real entry). */
  function observers() {
    const seen = new Map<Element, Array<(e: unknown[]) => void>>();
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(private cb: (e: unknown[]) => void) {}
        observe(el: Element) {
          seen.set(el, [...(seen.get(el) ?? []), this.cb]);
        }
        unobserve() {}
        disconnect() {}
      },
    );
    return seen;
  }
  /** The pane gets this box (0 x 0 = hidden): the observers of the scroller are told, as a browser would. */
  function resize(seen: Map<Element, Array<(e: unknown[]) => void>>, el: HTMLElement, w: number, h: number) {
    vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(h);
    vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(w);
    Object.defineProperties(el, { clientWidth: { value: w, configurable: true }, clientHeight: { value: h, configurable: true } });
    const entry = { target: el, contentRect: { width: w, height: h }, borderBoxSize: [{ inlineSize: w, blockSize: h }], contentBoxSize: [{ inlineSize: w, blockSize: h }] };
    for (const cb of seen.get(el) ?? []) cb([entry]);
  }
  /** Row heights as the "browser" currently lays them out; a hidden pane lays everything out at 0. */
  function layout(heights: { value: number }) {
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
      return this.classList.contains("transcript__row") ? heights.value : 400;
    });
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(700);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const h = this.classList.contains("transcript__row") ? heights.value : 400;
      return { x: 0, y: 0, top: 0, left: 0, right: 700, bottom: h, width: 700, height: h, toJSON: () => ({}) } as DOMRect;
    });
  }
  const tops = () => [...document.querySelectorAll<HTMLElement>(".transcript__row")].map((r) => Number.parseInt(r.style.transform.replace(/\D/g, "") || "0"));
  const talk = () => view([{ kind: "text.delta", messageId: "m", text: "answer" }, { kind: "text.done", messageId: "m" }]);

  it("reads the rows again when its pane comes back from a zero size: no row keeps a stale height, none is dropped", async () => {
    const seen = observers();
    const heights = { value: 60 };
    layout(heights);
    resize(seen, document.body, 700, 400);
    render(() => <Transcript agentId="a1" view={talk()} />);
    const log = await screen.findByRole("log");
    await new Promise((r) => setTimeout(r, 0));
    await waitFor(() => expect(tops().length).toBeGreaterThan(1));
    const count = tops().length;
    expect(tops()[1]).toBe(60);

    // hidden: display:none lays everything out at 0
    heights.value = 0;
    resize(seen, log, 0, 0);

    // shown again with taller rows, and WebKit never delivered the rows' own resize notifications
    heights.value = 140;
    resize(seen, log, 700, 400);
    await waitFor(() => expect(tops().length).toBe(count));
    await waitFor(() => expect(tops()[1]).toBe(140));
    vi.restoreAllMocks();
  });

  it("leaves the rows alone for a resize that keeps the width", async () => {
    const seen = observers();
    const heights = { value: 60 };
    layout(heights);
    resize(seen, document.body, 700, 400);
    render(() => <Transcript agentId="a1" view={talk()} />);
    const log = await screen.findByRole("log");
    await new Promise((r) => setTimeout(r, 0));
    await waitFor(() => expect(tops().length).toBeGreaterThan(1));
    heights.value = 140;
    resize(seen, log, 700, 380);
    expect(tops()[1]).toBe(60);
    vi.restoreAllMocks();
  });
});

describe("<Transcript> step limit", () => {
  beforeEach(() => {
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(900);
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(600);
    // virtual-core 3.19 measures the scroller with clientWidth/clientHeight.
    vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(900);
    vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(600);
  });
  afterEach(() => vi.restoreAllMocks());
  const tool = (i: number, extra: object = {}) => ({ kind: "tool.start", toolId: `t${i}`, name: "Read", toolKind: "read", input: { file_path: "/a" }, ...extra });
  const limit = [tool(1), tool(2), tool(3, { parentToolId: "t1" }), { kind: "turn.end", stopReason: "maxTurns" }];

  it("shows one row with the step count and a Continue button that sends 'Continue' as a new turn of the same run", async () => {
    const send = vi.spyOn(ipc, "agentSend").mockResolvedValue(undefined as never);
    render(() => <Transcript agentId="a1" view={view(limit)} />);
    expect(await screen.findByText("The run reached its step limit (2 steps).")).toBeTruthy();
    expect(screen.getAllByTestId("step-limit")).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(send).toHaveBeenCalledTimes(1);
    expect(send.mock.calls[0]![0]).toBe("a1");
    expect(send.mock.calls[0]![1]).toBe("Continue");
  });

  it("offers no Continue while a turn is running or once the user went on", async () => {
    const running = view([...limit, { kind: "user.message", messageId: "u2", text: "go on" }, { kind: "turn.start", turnId: "t2" }]);
    render(() => <Transcript agentId="a1" view={running} />);
    expect(await screen.findByText("The run reached its step limit (2 steps).")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Continue" })).toBeNull();
  });
});

describe("<Transcript> permission cards", () => {
  // jsdom has no layout: the virtualiser draws rows only for a scroller that has a size.
  beforeEach(() => {
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(900);
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(600);
    // virtual-core 3.19 measures the scroller with clientWidth/clientHeight.
    vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(900);
    vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(600);
  });
  afterEach(() => vi.restoreAllMocks());
  const exitPlan = { kind: "permission.request", reqId: "p1", toolId: "t1", intent: { class: "other", tool: "ExitPlanMode", summary: "ExitPlanMode: leave plan mode" }, options: ["allow_once", "deny"], plan: "## Plan\n1. do it", modes: ["ask", "edit", "automatic"] };

  it("renders ExitPlanMode as the plan approval card with the full plan", async () => {
    render(() => <Transcript agentId="a1" view={view([exitPlan])} />);
    expect(await screen.findByRole("group", { name: "Plan approval" })).toBeTruthy();
    expect(screen.getByText("do it")).toBeTruthy();
    expect(screen.queryByRole("group", { name: "Permission request" })).toBeNull();
  });

  it("still renders a delegate's ExitPlanMode and every other request as the ordinary card", async () => {
    const delegate = { ...exitPlan, intent: { ...exitPlan.intent, actor: { agentId: "s1", role: "developer" } } };
    const other = { kind: "permission.request", reqId: "p2", toolId: "t2", intent: { class: "exec", rawCommand: "ls", summary: "ls" }, options: ["allow_once", "allow_run", "deny"], sessionAllow: { kind: "exec", scope: "ls" } };
    render(() => <Transcript agentId="a1" view={view([delegate, other])} />);
    expect(await screen.findAllByRole("group", { name: "Permission request" })).toHaveLength(2);
    expect(screen.queryByRole("group", { name: "Plan approval" })).toBeNull();
    expect(screen.getByRole("button", { name: "Allow like this for this session" })).toBeTruthy();
  });
});

describe("<Transcript> as a conversation", () => {
  beforeEach(() => {
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(900);
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(600);
    // virtual-core 3.19 measures the scroller with clientWidth/clientHeight.
    vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(900);
    vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(600);
  });
  afterEach(() => vi.restoreAllMocks());
  const NOW = 1_760_000_000_000;
  const at = (seq: number, p: object) => ({ agentId: "a1", seq, ts: NOW + seq * 1000, provider: "claude", ...p }) as AgentEvent;
  const talk = (extra: object[]) => reduceEvents(emptyView("a1"), [at(1, { kind: "user.message", messageId: "u", text: "Show prices with the currency" }), ...extra.map((p, i) => at(i + 2, p))]);
  const text = (id: string, body: string) => [{ kind: "text.delta", messageId: id, text: body }, { kind: "text.done", messageId: id }];
  const tool = (id: string) => ({ kind: "tool.start", toolId: id, name: "Read", toolKind: "read", input: { file_path: "/a" } });

  it("puts your message in a bubble of its own, named for screen readers only, and the agent's under one avatar", async () => {
    const v = talk([...text("m1", "I read the file."), tool("t1"), ...text("m2", "Done.")]);
    render(() => <Transcript agentId="a1" view={v} />);
    const mine = (await screen.findByText("Show prices with the currency")).closest(".msg--user") as HTMLElement;
    expect(mine.hasAttribute("data-self")).toBe(true);
    expect(mine.querySelector(".msg__bubble")?.textContent).toContain("Show prices with the currency");
    expect(mine.querySelector(".msg__who")?.textContent).toBe("You");
    // three agent rows, one avatar and one line with the time
    expect(document.querySelectorAll(".msg-row")).toHaveLength(3);
    expect(document.querySelectorAll(".avatar")).toHaveLength(1);
    expect(document.querySelectorAll(".msg-row[data-lead]")).toHaveLength(1);
    expect(document.querySelectorAll(".msg-row .msg__meta time")).toHaveLength(1);
  });

  it("starts a new group, with its own avatar, after a turn marker or a message of yours", async () => {
    const v = talk([...text("m1", "First answer."), { kind: "turn.end", stopReason: "end_turn" }, { kind: "user.message", messageId: "u2", text: "And now?" }, ...text("m2", "Second answer.")]);
    render(() => <Transcript agentId="a1" view={v} />);
    await screen.findByText("Second answer.");
    expect(document.querySelectorAll(".avatar")).toHaveLength(2);
  });

  it("names the author of a teammate's prompts and keeps the label visible", async () => {
    render(() => <Transcript agentId="a1" view={talk([])} who="Jordan" readOnly />);
    const bubble = (await screen.findByText("Show prices with the currency")).closest(".msg--user") as HTMLElement;
    expect(bubble.hasAttribute("data-self")).toBe(false);
    expect(bubble.querySelector(".msg__who")?.textContent).toBe("Jordan");
  });

  it("copies a message and says so", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    render(() => <Transcript agentId="a1" view={talk(text("m1", "Use `Intl.NumberFormat`."))} />);
    const answer = (await screen.findByText(/Use/)).closest(".msg--agent") as HTMLElement;
    fireEvent.click(answer.querySelector<HTMLElement>(".msg__copy")!);
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("Use `Intl.NumberFormat`."));
    await waitFor(() => expect(answer.querySelector(".msg__copy")?.getAttribute("aria-label")).toBe("Copied"));
  });

  it("offers no copy button on a message that is still streaming", async () => {
    render(() => <Transcript agentId="a1" view={talk([{ kind: "text.delta", messageId: "m1", text: "Working on it" }])} />);
    const answer = (await screen.findByText("Working on it")).closest(".msg--agent") as HTMLElement;
    expect(answer.querySelector(".msg__copy")).toBeNull();
    expect(answer.hasAttribute("data-streaming")).toBe(true);
  });

  describe("the line under the conversation while the agent works", () => {
    const typing = () => document.querySelector<HTMLElement>(".transcript__typing");
    const says = () => typing()!.querySelector(".typing__text")!.textContent;
    const meta = () => [...typing()!.querySelectorAll(".typing__meta")].map((m) => m.textContent);
    /** The same log without a real clock (a replay): its stamps measure nothing. */
    const unclocked = (extra: object[]) => reduceEvents(emptyView("a1"), [ev(1, { kind: "user.message", messageId: "u", text: "Show prices with the currency" }), ...extra.map((p, i) => ev(i + 2, p))]);
    it("shows three dots and what the agent is doing while nothing streams", async () => {
      render(() => <Transcript agentId="a1" view={talk([{ kind: "turn.start", turnId: "t" }, tool("t1"), { kind: "tool.result", toolId: "t1", status: "ok" }, { kind: "status", state: "thinking" }])} />);
      await screen.findByText("Show prices with the currency");
      expect(typing()).toBeTruthy();
      expect(typing()!.querySelectorAll(".typing__dots i")).toHaveLength(3);
      expect(says()).toBe("Thinking…");
      expect(typing()!.getAttribute("aria-hidden")).toBe("true");
    });

    it("stays for the whole turn and counts its time and its calls, also while a call runs or a message streams", async () => {
      vi.spyOn(Date, "now").mockReturnValue(NOW + 1000 + 72_000);
      const running = render(() => <Transcript agentId="a1" view={talk([{ kind: "turn.start", turnId: "t" }, tool("t1"), { kind: "tool.result", toolId: "t1", status: "ok" }, tool("t2")])} />);
      await screen.findByText("Show prices with the currency");
      expect(document.querySelector(".act[data-live]")).toBeTruthy();
      expect(meta()).toEqual(["1 min 12 s", "2 calls"]);
      running.unmount();
      const streaming = render(() => <Transcript agentId="a1" view={talk([{ kind: "turn.start", turnId: "t" }, { kind: "text.delta", messageId: "m1", text: "Writing it" }])} />);
      await screen.findByText("Writing it");
      expect(meta()).toEqual(["1 min 12 s"]);
      streaming.unmount();
    });

    it("says at the end what the turn came to", async () => {
      render(() => <Transcript agentId="a1" view={talk([{ kind: "turn.start", turnId: "t" }, tool("t1"), { kind: "tool.result", toolId: "t1", status: "ok" }, ...text("m1", "Done."), { kind: "turn.end", stopReason: "endTurn" }])} />);
      expect((await screen.findByTestId("turn-summary")).textContent).toMatch(/^6 s.*1 call$/);
      expect(typing()).toBeNull();
    });

    it("without a clock it gives way to the live line of an activity group (Compact), and is there in the Detailed view", async () => {
      const running = unclocked([{ kind: "turn.start", turnId: "t" }, { kind: "status", state: "running" }, tool("t1")]);
      const compact = render(() => <Transcript agentId="a1" view={running} />);
      await screen.findByText("Show prices with the currency");
      expect(document.querySelector(".act[data-live]")).toBeTruthy();
      expect(typing()).toBeNull();
      compact.unmount();
      setToolActivity("detailed");
      try {
        render(() => <Transcript agentId="a1" view={running} />);
        await screen.findByText("Show prices with the currency");
        expect(says()).toBe("Working…");
        expect(meta()).toEqual([]);
      } finally {
        setToolActivity("compact");
      }
    });

    it("without a clock it is not there while a message streams (it has its own caret); it never is after the turn ended", async () => {
      const streaming = render(() => <Transcript agentId="a1" view={unclocked([{ kind: "turn.start", turnId: "t" }, { kind: "text.delta", messageId: "m1", text: "Working" }])} />);
      await screen.findByText("Working");
      expect(typing()).toBeNull();
      streaming.unmount();
      const ended = render(() => <Transcript agentId="a1" view={talk([{ kind: "turn.start", turnId: "t" }, ...text("m1", "Done."), { kind: "turn.end", stopReason: "end_turn" }])} />);
      await screen.findByText("Done.");
      expect(typing()).toBeNull();
      ended.unmount();
    });

    it("says it is waiting for you, without dots, when a request is open", async () => {
      const ask = { kind: "permission.request", reqId: "p", toolId: "t", intent: { class: "exec", summary: "Run ls" }, options: ["allowOnce", "deny"] };
      render(() => <Transcript agentId="a1" view={talk([{ kind: "turn.start", turnId: "t" }, ask])} />);
      await screen.findByText("Show prices with the currency");
      expect(typing()!.hasAttribute("data-waiting")).toBe(true);
      expect(says()).toBe("Waiting for you");
      expect(typing()!.querySelector(".typing__dots")).toBeNull();
    });
  });
});

describe("<Transcript> request cards", () => {
  it("an answered request folds into the tool activity, its decision stays in the summary and the focus goes to the composer", async () => {
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(900);
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(600);
    vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(900);
    vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(600);
    const asked = view([
      { kind: "status", state: "running" },
      { kind: "tool.start", toolId: "t1", name: "Bash", toolKind: "exec", input: { command: "pnpm install" } },
      { kind: "permission.request", reqId: "p1", toolId: "t1", intent: { class: "exec", summary: "pnpm install" }, options: ["allow_once", "deny"] },
    ]);
    const [v, setV] = createSignal(asked);
    render(() => (
      <div class="chat">
        <Transcript agentId="a1" view={v()} />
        <div class="composer">
          <textarea aria-label="draft" />
        </div>
      </div>
    ));
    const allow = await screen.findByRole("button", { name: /Allow once/ });
    allow.focus();
    fireEvent.click(allow);
    setV((cur) => markPermissionAnswered(cur, "p1", "allowOnce"));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("draft")));
    expect(document.querySelector("section.perm")).toBeNull();
    setV((cur) => reduceEvents(cur, [ev(20, { kind: "tool.result", toolId: "t1", status: "ok", output: "done" })]));
    await waitFor(() => expect(screen.getByRole("button", { name: /Tool activity/ }).textContent).toContain("you allowed 1 request"));
    vi.restoreAllMocks();
  });

  const asking = () => view([{ kind: "permission.request", reqId: "p-room", toolId: "t1", intent: { class: "exec", rawCommand: "pnpm install", summary: "Install" }, options: ["allowOnce", "deny"] }]);

  it("gives a request card the visible height of the scroller as its maximum, and follows the pane when it is resized", async () => {
    const observers: ResizeObserverCallback[] = [];
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(cb: ResizeObserverCallback) {
          observers.push(cb);
        }
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
    render(() => <Transcript agentId="a1" view={asking()} />);
    const log = await scroller(); // 400 px of visible height
    const resize = () => observers.forEach((cb) => cb([], {} as ResizeObserver));
    resize();
    expect(log.style.getPropertyValue("--perm-max")).toBe("384px");
    Object.defineProperty(log, "clientHeight", { value: 250, configurable: true });
    resize();
    expect(log.style.getPropertyValue("--perm-max")).toBe("234px");
    // a hidden pane (no height) keeps what it had, and a tiny one still leaves room for a title and a row of buttons
    Object.defineProperty(log, "clientHeight", { value: 0, configurable: true });
    resize();
    expect(log.style.getPropertyValue("--perm-max")).toBe("234px");
    Object.defineProperty(log, "clientHeight", { value: 60, configurable: true });
    resize();
    expect(log.style.getPropertyValue("--perm-max")).toBe("96px");
  });

  it("stays where a request was brought into view instead of pinning the end over it, and follows again once it is answered", async () => {
    const [v, setV] = createSignal(asking());
    let seq = 40;
    render(() => <Transcript agentId="a1" view={v()} />);
    const log = await scroller();
    await frame();
    // the card's own code scrolled the list so that the whole card shows; that is not the end of the list
    log.scrollTop = 300;
    log.dispatchEvent(new CustomEvent(REVEAL_EVENT));
    fireEvent.scroll(log);
    setV((cur) => reduceEvents(cur, [ev(++seq, { kind: "text.delta", messageId: "m9", text: "meanwhile" })]));
    await frame();
    await frame();
    expect(log.scrollTop).toBe(300);
    // the person did not scroll away: no "jump" button over the card's buttons
    expect(jump()).toBeNull();
    setV((cur) => reduceEvents(cur, [ev(++seq, { kind: "permission.resolved", reqId: "p-room", outcome: "allow", by: "user" })]));
    await waitFor(() => expect(log.scrollTop).toBe(5000));
  });

  it("lets go of that hold when the person scrolls", async () => {
    render(() => <Transcript agentId="a1" view={asking()} />);
    const log = await scroller();
    await frame();
    log.scrollTop = 300;
    log.dispatchEvent(new CustomEvent(REVEAL_EVENT));
    log.dispatchEvent(new WheelEvent("wheel", { deltaY: -40 }));
    await waitFor(() => expect(jump()).toBeTruthy());
    expect(jump()!.getAttribute("aria-label")).toBe("Jump to request");
  });

  it("drops the typing line while the turn is throttled: the notice above the composer says it", async () => {
    const working = view([{ kind: "status", state: "running" }, { kind: "tool.start", toolId: "t1", name: "Read", toolKind: "read", summary: "a.ts" }, { kind: "tool.result", toolId: "t1", status: "ok" }]);
    const { unmount } = render(() => <Transcript agentId="a1" view={working} />);
    await screen.findByRole("log");
    expect(document.querySelector(".transcript__typing")).toBeTruthy();
    unmount();
    render(() => <Transcript agentId="a1" view={reduceEvents(working, [ev(30, { kind: "status", state: "throttled", retryAfterMs: 60_000, scope: "5-hour window" })])} />);
    await screen.findByRole("log");
    expect(document.querySelector(".transcript__typing")).toBeNull();
  });
});
