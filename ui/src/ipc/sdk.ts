import { call, subscribe } from "./rpc";
import type { Unsubscribe } from "./index";

/** What the sidecar says about the installed Claude Agent SDK (`crates/agent_host/src/sdk_setup.rs`). */
export interface SdkCheck {
  ok: boolean;
  version?: string;
  /** `sdk_missing`, `sdk_incompatible`, `sdk_unverified` or `sdk_broken`. */
  code?: string;
  detail?: string;
}

/** What an install would download, shown before anything is downloaded. */
export interface SdkInstallPlan {
  planId: string;
  version: string;
  packages: number;
  files: number;
  hosts: string[];
  /** The folder, with the home shown as `~`. */
  dir: string;
}

export interface SdkProgress {
  phase: string;
  done: number;
  total: number;
}

export interface SdkIpc {
  /** Hashes the installed files (some seconds); downloads and changes nothing. */
  check(): Promise<SdkCheck>;
  plan(): Promise<SdkInstallPlan>;
  /** Installs the plan the person confirmed. Rejects with `sdkPlanChanged` when it is another one by now, `sdkSetupNetwork`, `sdkSetupBusy`, ... */
  install(planId: string): Promise<SdkCheck>;
  onProgress(cb: (p: SdkProgress) => void): Unsubscribe;
}

export function createTauriSdk(): SdkIpc {
  return {
    check: () => call("sdk_check"),
    plan: () => call("sdk_install_plan"),
    install: (planId) => call("sdk_install", { planId }),
    onProgress: (cb) => subscribe<SdkProgress>("sdk:progress", cb),
  };
}

/** A browser or a test: the SDK is fine and an install does nothing but say so. */
export function createMockSdk(): SdkIpc {
  const listeners = new Set<(p: SdkProgress) => void>();
  return {
    check: async () => ({ ok: true, version: "0.3.287" }),
    plan: async () => ({ planId: "0.3.287:mock", version: "0.3.287", packages: 102, files: 6669, hosts: ["registry.npmjs.org"], dir: "~/Library/Application Support/IntelyIDE/sdk" }),
    install: async () => {
      for (const p of [{ phase: "download", done: 102, total: 102 }, { phase: "verify", done: 0, total: 0 }, { phase: "install", done: 0, total: 0 }]) listeners.forEach((cb) => cb(p));
      return { ok: true, version: "0.3.287" };
    },
    onProgress: (cb) => {
      listeners.add(cb);
      return () => void listeners.delete(cb);
    },
  };
}
