import { describe, expect, it } from "vitest";
import { buildRows, currentStep, emptyView, placePlans, reduceEvents, type PlanCardItem } from "./agent-reducer";
import type { AgentEvent } from "./agent-types";

const run = (events: object[]) =>
  reduceEvents(
    emptyView("a1"),
    events.map((p, i) => ({ agentId: "a1", seq: i + 1, ts: i + 1, provider: "claude", ...p }) as AgentEvent),
  );
const ask = (id: string) => ({ kind: "user.message", messageId: id, text: id });
const say = (id: string) => ({ kind: "text.delta", messageId: id, text: id });
const plan = (...status: ("pending" | "inProgress" | "done")[]) => ({
  kind: "plan",
  items: status.map((s, i) => ({ id: String(i + 1), content: `Step ${i + 1}`, active: `Doing step ${i + 1}`, status: s })),
});
const cards = (events: object[]) => run(events).items.filter((i): i is PlanCardItem => i.type === "plan");
/** The transcript as the person reads it: the message texts and the done/total of the lists. */
const reads = (events: object[]) =>
  placePlans(buildRows(run(events).items)).map(({ item }) =>
    item.type === "plan" ? `${item.items.filter((i) => i.status === "done").length}/${item.items.length}` : item.type === "user" || item.type === "text" ? item.text : item.type,
  );

describe("the task list", () => {
  it("is one card that is updated in place", () => {
    const list = cards([ask("q"), plan("inProgress", "pending"), plan("done", "inProgress")]);
    expect(list).toHaveLength(1);
    expect(list[0].items.map((i) => i.status)).toEqual(["done", "inProgress"]);
  });

  it("stands under everything the agent did for the message, not where its first step was written down", () => {
    expect(reads([ask("q"), plan("inProgress", "pending"), say("one"), say("two")])).toEqual(["q", "one", "two", "0/2"]);
  });

  it("stays with its message once it was finished, and the next message gets a card of its own", () => {
    expect(reads([ask("q1"), plan("done", "done"), say("one"), ask("q2"), say("two"), plan("inProgress")])).toEqual(["q1", "one", "2/2", "q2", "two", "0/1"]);
  });

  it("moves on with the work when a list that is not finished goes on after another message", () => {
    expect(reads([ask("q1"), plan("done", "inProgress"), say("one"), ask("q2"), say("two"), plan("done", "done")])).toEqual(["q1", "one", "q2", "two", "2/2"]);
  });

  it("is not drawn when every task was deleted", () => {
    expect(reads([ask("q"), plan("pending"), say("one"), plan()])).toEqual(["q", "one"]);
  });

  it("names the step the run is at, from the newest list", () => {
    expect(currentStep(run([ask("q1"), plan("done"), ask("q2"), plan("done", "inProgress")]).items)?.active).toBe("Doing step 2");
    expect(currentStep(run([ask("q1"), plan("done")]).items)).toBeUndefined();
    expect(currentStep([])).toBeUndefined();
  });
});
