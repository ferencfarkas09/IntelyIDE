import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createMockUsage, setUsageApi } from "./api";
import { limits, planShown, refreshLimits, resetUsage, setPlanAccount } from "./store";
import type { PlanLimits } from "./types";

const week = (utilization: number): PlanLimits => ({ available: true, plan: "max", sevenDay: { utilization, resetsAt: "2099-01-01T00:00:00Z" } }) as PlanLimits;
const used = () => planShown()?.limits.sevenDay?.utilization;

describe("the plan of the account the open run works with", () => {
  const read = vi.fn(async (account?: string) => (account === "out" ? ({ available: false, reason: "notSignedIn" } as PlanLimits) : week(account ? 42 : 15)));
  beforeEach(() => {
    resetUsage();
    read.mockClear();
    setUsageApi({ ...createMockUsage(0, 0), limits: read });
  });
  afterEach(() => setUsageApi(undefined));

  it("keeps a reading per account and never shows one account's numbers for another", async () => {
    await refreshLimits();
    expect(used()).toBe(15);
    setPlanAccount("work");
    expect(planShown(), "nothing was read for it yet").toBeUndefined();
    await refreshLimits();
    expect([used(), read.mock.calls.at(-1)]).toEqual([42, ["work"]]);
    setPlanAccount("out");
    await refreshLimits();
    expect(planShown()).toBeUndefined();
    setPlanAccount(undefined);
    expect(used()).toBe(15);
  });

  it("leaves the Usage view and the Dashboard with the login of this computer", async () => {
    await refreshLimits();
    setPlanAccount("work");
    await refreshLimits();
    expect(limits()).toMatchObject({ sevenDay: { utilization: 15 } });
  });

  it("files a late answer under the account it was asked for", async () => {
    let answer: (l: PlanLimits) => void = () => {};
    read.mockImplementationOnce(() => new Promise((r) => (answer = r)));
    const first = refreshLimits();
    setPlanAccount("work");
    await refreshLimits();
    answer(week(99));
    await first;
    expect(used()).toBe(42);
    setPlanAccount(undefined);
    expect(used()).toBe(99);
  });
});
