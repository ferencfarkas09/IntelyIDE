import { cleanup, configure, fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../ipc", async (orig) => {
  const mod = await orig<typeof import("../../ipc")>();
  const { createMockIpc } = await import("../../ipc/mock");
  return { ...mod, ipc: createMockIpc("normal", { delayScale: 0 }) };
});
const rpc = vi.hoisted(() => ({ call: vi.fn(async () => undefined), subscribe: vi.fn(() => () => {}) }));
vi.mock("../../ipc/rpc", async (orig) => ({ ...(await orig<object>()), ...rpc }));

import { ipc } from "../../ipc";
import { createTauriSdk } from "../../ipc/sdk";
import type { ProviderInfo } from "../../ipc/providers";
import { ErrorCard } from "../../components/chat/Cards";
import { TranscriptRun } from "../../components/chat/PluginRefusal";
import { installDomStubs } from "../../store/testing-u2";
import type { ErrorItem } from "../../store/agent-reducer";
import { SdkInstall } from "./SdkInstall";
import { checkAfterUpdate, SDK_OK_KEY } from "./SdkWatcher";

configure({ asyncUtilTimeout: 10000 });
installDomStubs();
beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});
const click = async (name: string) => fireEvent.click(await screen.findByRole("button", { name }));

describe("<SdkInstall>", () => {
  it("shows what would be downloaded first, and installs that plan only after the second click", async () => {
    const install = vi.spyOn(ipc.sdk, "install");
    const onDone = vi.fn();
    render(() => <SdkInstall onDone={onDone} />);
    await click("Install it now");
    expect(await screen.findByText(/0\.3\.287 \(102 packages\) from registry\.npmjs\.org/)).toBeTruthy();
    expect(install).not.toHaveBeenCalled();
    await click("Download and install");
    await waitFor(() => expect(onDone).toHaveBeenCalledOnce());
    expect(install).toHaveBeenCalledWith("0.3.287:mock");
    expect(screen.getByTestId("sdk-install").textContent).toContain("is installed");
  });

  it("Cancel downloads nothing", async () => {
    const install = vi.spyOn(ipc.sdk, "install");
    render(() => <SdkInstall />);
    await click("Install it now");
    await click("Cancel");
    expect(await screen.findByRole("button", { name: "Install it now" })).toBeTruthy();
    expect(install).not.toHaveBeenCalled();
  });

  it("says why it failed and can be tried again; a check that is not ok afterwards is a failure too", async () => {
    vi.spyOn(ipc.sdk, "install").mockRejectedValueOnce({ code: "sdkSetupNetwork", message: "ENOTFOUND" }).mockResolvedValueOnce({ ok: false, code: "sdk_unverified", detail: "file x" });
    const onDone = vi.fn();
    render(() => <SdkInstall onDone={onDone} />);
    await click("Install it now");
    await click("Download and install");
    expect((await screen.findByRole("alert")).textContent).toMatch(/registry\.npmjs\.org could not be reached\. ENOTFOUND/);
    await click("Try again");
    await click("Download and install");
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("sdk_unverified: file x"));
    expect(onDone).not.toHaveBeenCalled();
  });
});

describe("the check after an update", () => {
  const claude = async (state: ProviderInfo["state"]) => vi.spyOn(ipc.providers, "list").mockResolvedValue([{ ...(await ipc.providers.detect()).find((p) => p.id === "claude")!, state }]);

  it("runs once per version while the SDK is good, and again and again while it is not", async () => {
    await claude("ready");
    const check = vi.spyOn(ipc.sdk, "check").mockResolvedValue({ ok: false, code: "sdk_unverified", detail: "x" });
    expect(await checkAfterUpdate("1.17.0")).toMatchObject({ code: "sdk_unverified" });
    expect(await checkAfterUpdate("1.17.0")).toMatchObject({ code: "sdk_unverified" });
    check.mockResolvedValue({ ok: true, version: "0.3.287" });
    expect(await checkAfterUpdate("1.17.0")).toBeUndefined();
    expect(localStorage.getItem(SDK_OK_KEY)).toContain("1.17.0");
    check.mockClear();
    expect(await checkAfterUpdate("1.17.0")).toBeUndefined();
    expect(check).not.toHaveBeenCalled();
    await checkAfterUpdate("1.18.0");
    expect(check).toHaveBeenCalledOnce();
  });

  it("is silent when Claude is off or not installed, without a version, and when the check cannot be made", async () => {
    const check = vi.spyOn(ipc.sdk, "check").mockResolvedValue({ ok: false, code: "sdk_missing" });
    for (const state of ["off", "blocked", "notInstalled"] as const) {
      await claude(state);
      expect(await checkAfterUpdate("1.17.0")).toBeUndefined();
    }
    expect(await checkAfterUpdate(undefined)).toBeUndefined();
    expect(check).not.toHaveBeenCalled();
    await claude("ready");
    check.mockRejectedValue({ code: "nodeNotFound", message: "x" });
    expect(await checkAfterUpdate("1.17.0")).toBeUndefined();
  });
});

describe("a run that could not start because of the SDK", () => {
  const error = (message: string): ErrorItem => ({ type: "error", key: "e", seq: 1, ts: 1, class: "provider", message, retryable: false }) as ErrorItem;
  const card = (message: string, run: string | undefined) => render(() => <TranscriptRun.Provider value={() => run}><ErrorCard item={error(message)} canRetry={false} onRetry={() => {}} /></TranscriptRun.Provider>);

  it("offers the install in its card, not in a shared transcript and not for another error", async () => {
    const own = card("sdk_unverified: file node_modules/x does not match the pinned tree", "a1");
    expect(await screen.findByRole("button", { name: "Install it now" })).toBeTruthy();
    own.unmount();
    for (const [message, run] of [["sdk_unverified: file x", undefined], ["the session ended", "a1"]] as const) {
      const r = card(message, run);
      await new Promise((ok) => setTimeout(ok, 20));
      expect(screen.queryByTestId("sdk-install")).toBeNull();
      r.unmount();
    }
  });
});

describe("the backend calls", () => {
  it("uses the commands of src-tauri/src/modules/sdk.rs", async () => {
    const sdk = createTauriSdk();
    await Promise.all([sdk.check(), sdk.plan(), sdk.install("p")]);
    sdk.onProgress(() => {});
    expect(rpc.call.mock.calls).toEqual([["sdk_check"], ["sdk_install_plan"], ["sdk_install", { planId: "p" }]]);
    expect((rpc.subscribe.mock.calls as unknown[][]).map((c) => c[0])).toEqual(["sdk:progress"]);
  });
});
