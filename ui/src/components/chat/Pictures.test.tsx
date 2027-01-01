import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AttachmentRef } from "@intely/protocol";
import { createMockApi, setAttachApi } from "../../modules/attachments/api";
import { thumbUrl } from "../../modules/attachments/Chips";
import Lightbox, { closeLightbox, lightboxImage, openGallery } from "../../modules/attachments/lightbox";
import { buildRows, emptyView, reduceEvents, type PlanCardItem, type ToolItem } from "../../store/agent-reducer";
import type { AgentEvent } from "../../store/agent-types";
import { installDomStubs } from "../../store/testing-u2";
import { groupRows } from "../../store/toolGroups";
import { ActivityGroup, type OpenState } from "./Activity";
import { PlanCard } from "./Cards";
import { Pictures } from "./Pictures";
import { shownOutput } from "./Tools";

installDomStubs();

let made = 0;
/** Ids differ per test: the thumbnails are kept for the life of the page. */
const pic = (name: string): AttachmentRef => ({ id: `${name}-${++made}`, name: `${name}.png`, mime: "image/png", size: 2048, kind: "image", sha256: "x" });
const gone = new Set<string>();
const reads = vi.fn();
let revoked: string[] = [];

beforeEach(() => {
  gone.clear();
  reads.mockClear();
  revoked = [];
  let n = 0;
  globalThis.URL.createObjectURL = () => `blob:${++n}`;
  globalThis.URL.revokeObjectURL = (u) => void revoked.push(u);
  setAttachApi({
    ...createMockApi(),
    read: async (_draft: string | undefined, id: string) => {
      reads(id);
      if (gone.has(id)) throw new Error("no such attachment");
      return new Blob([id]);
    },
  });
});
afterEach(() => {
  closeLightbox();
  cleanup();
  setAttachApi(undefined);
});
const openState = (): OpenState => {
  const [m, setM] = createSignal<Record<string, boolean>>({});
  return { isOpen: (k) => m()[k], toggle: (k, v) => setM((x) => ({ ...x, [k]: v })) };
};

describe("<Pictures>", () => {
  it("draws every picture, and only the newest ones with +N where the room is one line", async () => {
    const items = ["a", "b", "c", "d", "e"].map(pic);
    const { unmount } = render(() => <Pictures items={items} />);
    expect(await screen.findAllByTestId("tool-picture")).toHaveLength(5);
    expect(screen.queryByText("+2")).toBeNull();
    unmount();
    render(() => <Pictures items={items} max={3} size="line" />);
    await waitFor(() => expect(screen.getAllByTestId("tool-picture").map((b) => b.title)).toEqual(["c.png", "d.png", "e.png"]));
    expect(screen.getByRole("button", { name: /5/ }).textContent).toBe("+2");
  });

  it("opens the picture that was clicked, and the first one from +N, among all of them", async () => {
    const items = ["a", "b", "c", "d"].map(pic);
    render(() => <Pictures items={items} max={2} />);
    fireEvent.click((await screen.findAllByTestId("tool-picture"))[1]);
    expect(lightboxImage()?.name).toBe("d.png");
    fireEvent.click(screen.getByText("+2"));
    expect(lightboxImage()?.name).toBe("a.png");
  });

  it("keeps the place of a picture that was cleaned up and says so", async () => {
    const item = pic("old");
    gone.add(item.id);
    render(() => <Pictures items={[item]} />);
    expect((await screen.findByText(/old\.png/)).closest(".pic--none")).toBeTruthy();
    expect(screen.queryByTestId("tool-picture")).toBeNull();
  });

  it("renders nothing without pictures", () => {
    render(() => <Pictures items={[]} />);
    expect(screen.queryByTestId("tool-pictures")).toBeNull();
  });
});

describe("the viewer", () => {
  const key = (k: string) => fireEvent.keyDown(window, { key: k });

  it("pages with the arrows, stops at both ends, counts, and closes with Escape", async () => {
    render(() => <Lightbox />);
    openGallery(["a", "b", "c"].map((name) => ({ name, src: `blob:${name}` })), 1);
    const box = await screen.findByTestId("att-lightbox");
    expect(box.textContent).toContain("2/3");
    key("ArrowRight");
    key("ArrowRight");
    expect(lightboxImage()?.name).toBe("c");
    expect(box.textContent).toContain("3/3");
    for (let i = 0; i < 4; i++) key("ArrowLeft");
    expect(lightboxImage()?.name).toBe("a");
    await waitFor(() => expect(within(box).getByRole("img").getAttribute("src")).toBe("blob:a"));
    key("Escape");
    expect(screen.queryByTestId("att-lightbox")).toBeNull();
  });

  it("has no arrows for one picture, and says when the picture is gone", async () => {
    render(() => <Lightbox />);
    openGallery([{ name: "lost.png", load: async () => undefined }], 0);
    const box = await screen.findByTestId("att-lightbox");
    await waitFor(() => expect(box.querySelector(".att-lightbox__gone")?.textContent).toContain("lost.png"));
    expect(box.querySelector(".att-lightbox__count")).toBeNull();
  });
});

describe("thumbUrl", () => {
  it("reads a picture once, and frees the oldest ones when there are very many", async () => {
    const first = pic("first").id;
    const url = await thumbUrl(first);
    expect(await thumbUrl(first)).toBe(url);
    expect(reads).toHaveBeenCalledTimes(1);
    for (let i = 0; i < 240; i++) await thumbUrl(pic("more").id);
    await waitFor(() => expect(revoked).toContain(url));
    expect(await thumbUrl(first)).not.toBe(url); // read again, not a dead address
  });
});

describe("pictures of tool calls", () => {
  const group = (images: AttachmentRef[][]) => {
    const events = images.flatMap((list, i) => [
      { kind: "tool.start", toolId: `t${i}`, name: "Read", toolKind: "read", input: { file_path: `${i}.png` } },
      { kind: "tool.result", toolId: `t${i}`, status: "ok", output: "[image]", images: list },
    ]);
    const v = reduceEvents(emptyView("a1"), events.map((p, i) => ({ agentId: "a1", seq: i + 1, ts: i + 1, provider: "claude", ...p }) as AgentEvent));
    return groupRows(buildRows(v.items)).find((r) => r.group)!.group!;
  };

  it("show on the line of the folded group, and under their own call once it is open", async () => {
    const g = group([[pic("a")], [pic("b"), pic("c")], [pic("d")]]);
    const state = openState();
    render(() => <ActivityGroup group={g} state={state} live={false} member={() => null} />);
    await waitFor(() => expect(screen.getAllByTestId("tool-picture").map((b) => b.title)).toEqual(["b.png", "c.png", "d.png"]));
    expect(screen.getByText("+1")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Read 3 files/ }));
    await waitFor(() => expect(screen.getAllByTestId("tool-picture")).toHaveLength(4));
    expect(screen.getAllByTestId("tool-pictures")).toHaveLength(3);
    expect(screen.queryByText("+1")).toBeNull();
  });

  it("take the place of the [image] lines of the output, and of those only", () => {
    const item = (output: string, images?: AttachmentRef[]) => shownOutput({ output, images } as ToolItem);
    expect(item("[image]", [pic("a")])).toBeUndefined();
    expect(item("Saved.\n[image]\nDone.", [pic("a")])).toBe("Saved.\nDone.");
    expect(item("[image]")).toBe("[image]");
  });
});

describe("<PlanCard>", () => {
  const item = (...status: PlanCardItem["items"][number]["status"][]): PlanCardItem => ({
    key: "plan",
    ts: 1,
    type: "plan",
    items: status.map((s, i) => ({ content: `Step ${i + 1}`, active: `Doing step ${i + 1}`, status: s })),
  });

  it("counts what is done and marks the step it is at", () => {
    render(() => <PlanCard item={item("done", "inProgress", "pending")} live />);
    const head = screen.getByRole("button", { expanded: true });
    expect(head.textContent).toContain("Tasks");
    expect(head.textContent).toContain("1/3");
    const steps = screen.getAllByRole("listitem");
    expect(steps.map((s) => s.dataset.status)).toEqual(["done", "inProgress", "pending"]);
    expect(steps.map((s) => s.getAttribute("aria-current"))).toEqual([null, "step", null]);
    expect(screen.getByRole("region", { name: "Tasks" }).hasAttribute("data-complete")).toBe(false);
  });

  it("folds to one line that still names the current step", () => {
    render(() => <PlanCard item={item("done", "inProgress")} />);
    const head = screen.getByRole("button");
    expect(head.textContent).not.toContain("Doing step 2");
    fireEvent.click(head);
    expect(head.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryAllByRole("listitem")).toHaveLength(0);
    expect(head.textContent).toContain("Doing step 2");
  });

  it("is marked once everything is done", () => {
    render(() => <PlanCard item={item("done", "done")} />);
    expect(screen.getByRole("region", { name: "Tasks" }).hasAttribute("data-complete")).toBe(true);
  });
});
