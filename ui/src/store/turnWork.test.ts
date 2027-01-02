import { describe, expect, it } from "vitest";
import type { TranscriptItem } from "./agent-reducer";
import { turnSoFar, turnWork, worthTelling } from "./turnWork";

const T0 = 1_760_000_000_000;
const item = (o: object): TranscriptItem => ({ seq: 0, ...o }) as unknown as TranscriptItem;
const user = (key: string, ts: number) => item({ key, ts, type: "user", text: "go" });
const turn = (key: string, ts: number) => item({ key, ts, type: "turn", stopReason: "endTurn" });
const call = (key: string, over: object = {}) => item({ key, ts: T0, type: "tool", toolId: key, name: "Edit", toolKind: "edit", status: "ok", ...over });
const diff = (path: string, old: string | null, text: string) => ({ diff: { path, old, new: text } });

describe("turnWork", () => {
  it("adds up the time, the calls and the files between the message and the end of the turn", () => {
    const items = [
      user("u1", T0),
      call("a", diff("src/a.ts", "one\ntwo", "one\n2\nthree")),
      call("b", diff("src/a.ts", "x", "y")),
      call("c", diff("src/new.ts", null, "n1\nn2")),
      turn("e1", T0 + 72_000),
    ];
    expect(turnWork(items, "e1")).toEqual({
      ms: 72_000,
      calls: 3,
      files: [
        { path: "src/a.ts", added: 3, removed: 2 },
        { path: "src/new.ts", added: 2, removed: 0 },
      ],
    });
  });

  it("keeps the turns apart", () => {
    const items = [user("u1", T0), call("a", diff("a", null, "1")), turn("e1", T0 + 5000), user("u2", T0 + 9000), call("b"), turn("e2", T0 + 10_000)];
    expect(turnWork(items, "e2")).toEqual({ ms: 1000, calls: 1, files: [] });
  });

  it("leaves out edits that were refused or failed; an edit of a subagent counts, its call does not", () => {
    const items = [
      user("u1", T0),
      call("a", { ...diff("a", null, "1"), status: "denied" }),
      call("b", { ...diff("b", null, "1"), status: "error" }),
      call("task"),
      call("kid", { ...diff("c", null, "1"), parentToolId: "task" }),
      turn("e1", T0 + 1000),
    ];
    const work = turnWork(items, "e1");
    expect(work.calls).toBe(3);
    expect(work.files.map((f) => f.path)).toEqual(["c"]);
  });

  it("says no time when the stamps are not a real clock or run backwards", () => {
    expect(turnWork([user("u1", 1), turn("e1", 90_000)], "e1").ms).toBeUndefined();
    expect(turnWork([user("u1", T0), turn("e1", T0 - 1)], "e1").ms).toBeUndefined();
    expect(turnWork([], "gone")).toEqual({ calls: 0, files: [] });
  });
});

describe("turnSoFar", () => {
  it("is the turn at work only", () => {
    expect(turnSoFar([user("u1", T0), call("a"), turn("e1", T0 + 1), user("u2", T0 + 50), call("b"), call("c", { parentToolId: "b" })])).toEqual({ since: T0 + 50, calls: 1 });
    expect(turnSoFar([user("u1", 5)]).since).toBeUndefined();
  });
});

describe("worthTelling", () => {
  it("is a second of work or a changed file", () => {
    expect(worthTelling([user("u1", T0)], T0 + 999)).toBe(false);
    expect(worthTelling([user("u1", T0)], T0 + 1000)).toBe(true);
    expect(worthTelling([user("u1", 1), call("a", diff("a", null, "1"))], 2)).toBe(true);
    expect(worthTelling([user("u1", 1), call("a", { ...diff("a", null, "1"), status: "denied" })], 2)).toBe(false);
  });
});
