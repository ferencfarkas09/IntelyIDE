import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../ipc", async (orig) => {
  const mod = await orig<typeof import("../../ipc")>();
  const { createMockIpc } = await import("../../ipc/mock");
  return { ...mod, ipc: createMockIpc("normal", { delayScale: 0 }) };
});

import { ipc } from "../../ipc";
import { createMockServers, type MockServersHandle } from "../../ipc/mock/servers";
import { resetSettings } from "../../platform/settings";
import { installDomStubs } from "../../store/testing-u2";
import ServersSection from "./ServersSection";
import { resetServers } from "./store";
import { cardChip, destinationOf, hostOk, parsePort, recoveryOf, scrub, shortFingerprint, userOk, validateAddress } from "./wizardLogic";

installDomStubs();
vi.setConfig({ testTimeout: 30000 });

const WRONG = "hunter2-wrong-password";
const RIGHT = "correct horse";

let mock: MockServersHandle;
beforeEach(() => {
  resetServers();
  mock = createMockServers({ stepMs: 0 });
  (ipc as { servers: unknown }).servers = mock;
});
afterEach(() => {
  cleanup();
  resetSettings();
  vi.restoreAllMocks();
});

const card = (name: string) => within(screen.getByRole("listitem", { name }));
const open = async () => {
  render(() => <ServersSection />);
  await screen.findByRole("listitem", { name: "Build server" });
};
const dialog = async () => within(await screen.findByRole("dialog"));
const type = (label: string | RegExp, value: string) => fireEvent.input(screen.getByLabelText(label), { target: { value } });
const click = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));

/** Address step filled in and the host key read. */
async function toHostKey(host = "new.example.test") {
  await open();
  click("Add server");
  await dialog();
  type("Name", "New box");
  type("Address", host);
  type("User", "dev");
  click("Read host key");
}

async function toCredentials(host = "new.example.test") {
  await toHostKey(host);
  fireEvent.click(await screen.findByRole("button", { name: "Trust this key" }));
  await screen.findByText(/Trusted\. This key is saved/);
  click("Continue");
  await screen.findByRole("heading", { name: "How do you sign in?" });
}

describe("wizardLogic", () => {
  it("checks the address the way the backend does", () => {
    expect(hostOk("build1.example.test")).toBe(true);
    for (const bad of ["", "-oProxyCommand=x", "a b", "a..b", "a;b", "a/b", "x".repeat(254)]) expect(hostOk(bad)).toBe(false);
    expect(userOk("dev")).toBe(true);
    expect(userOk("-x")).toBe(false);
    expect(parsePort("22")).toBe(22);
    for (const bad of ["", "0", "65536", "2x", "-1", "1.5"]) expect(parsePort(bad)).toBeUndefined();
    expect(Object.keys(validateAddress({ name: "", host: "-x", user: "", port: "0" })).sort()).toEqual(["host", "name", "port", "user"]);
    expect(destinationOf({ name: "n", host: " h.test ", user: " dev ", port: "22" })).toBe("dev@h.test");
  });
  it("shortens a fingerprint, scrubs a secret and picks the chip and recovery", () => {
    expect(shortFingerprint("SHA256:nThbg6kXUpJWGl7E1IGOCspRomTxdCARLviKw6E5SY8")).toBe("SHA256:nThbg6k…6E5SY8");
    expect(scrub("login with hunter2 failed", "hunter2")).toBe("login with *** failed");
    expect(scrub("nothing", "")).toBe("nothing");
    expect(cardChip({ state: "needsSignIn", status: undefined }).id).toBe("needsSignIn");
    expect(cardChip({ state: "hostKeyChanged", status: undefined }).tone).toBe("danger");
    expect(cardChip({ state: "connected", status: undefined }).id).toBe("unchecked");
    expect(recoveryOf("needsSignIn", true)).toBe("signIn");
    expect(recoveryOf("hostKeyChanged", true)).toBe("review");
    expect(recoveryOf("unreachable", false)).toBe("testAgain");
    expect(recoveryOf("connected", true)).toBeUndefined();
  });
});

describe("the wizard", () => {
  it("goes from the address to a connected server, and saves the server only after the explicit Trust", async () => {
    await open();
    const save = vi.spyOn(ipc.servers, "save");
    const trust = vi.spyOn(ipc.servers, "hostKeyTrust");
    click("Add server");
    const d = await dialog();
    expect(d.getByRole("heading", { name: "Where is the server?" })).toBeTruthy();
    type("Name", "New box");
    type("Address", "new.example.test");
    type("User", "dev");
    click("Read host key");
    // the fingerprint and the randomart are shown, nothing is trusted or saved yet
    expect((await screen.findByTestId("fingerprint")).textContent).toMatch(/^SHA256:/);
    expect(screen.getByRole("img", { name: /Randomart picture/ }).textContent).toContain("[ED25519 256]");
    expect(trust).not.toHaveBeenCalled();
    expect(save).not.toHaveBeenCalled();
    expect((screen.getByRole("button", { name: "Continue" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Trust this key" }));
    await screen.findByText(/Trusted\. This key is saved/);
    expect(trust).toHaveBeenCalledWith("new.example.test", 22, expect.stringMatching(/^SHA256:/));
    click("Continue");
    await screen.findByRole("heading", { name: "How do you sign in?" });
    // saved switched off, with the port explicit
    expect(save).toHaveBeenCalledWith(expect.objectContaining({ name: "New box", destination: "dev@new.example.test", port: 22, enabled: false }));
    // the default is the existing key or agent
    expect((screen.getByRole("radio", { name: /existing key or agent/ }) as HTMLInputElement).checked).toBe(true);
    click("Sign in and check");
    await screen.findByRole("heading", { name: "The server is connected" });
    click("Finish");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(save.mock.calls.at(-1)![0]).toMatchObject({ enabled: true });
    expect(card("New box").getByText("Key login")).toBeTruthy();
  });

  it("shows a known key without asking for trust", async () => {
    await toHostKey("build1");
    expect(await screen.findByText(/already saved, so it matches/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Trust this key" })).toBeNull();
    expect((screen.getByRole("button", { name: "Continue" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("refuses a changed key: no Trust button, a clear explanation, and a forget flow that needs the host typed exactly", async () => {
    const trust = vi.spyOn(ipc.servers, "hostKeyTrust");
    const forget = vi.spyOn(ipc.servers, "hostKeyForget");
    await toHostKey("changed.example.test");
    expect(await screen.findByText("The host key has changed")).toBeTruthy();
    expect(screen.getByText(/will not replace the saved key by itself/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Trust this key" })).toBeNull();
    expect((screen.getByRole("button", { name: "Continue" }) as HTMLButtonElement).disabled).toBe(true);
    const forgetBtn = screen.getByRole("button", { name: "Forget saved key" }) as HTMLButtonElement;
    expect(forgetBtn.disabled).toBe(true);
    fireEvent.input(screen.getByLabelText(/Type the host name changed.example.test/), { target: { value: "Changed.example.test" } });
    expect(forgetBtn.disabled).toBe(true);
    fireEvent.input(screen.getByLabelText(/Type the host name/), { target: { value: "changed.example.test" } });
    expect(forgetBtn.disabled).toBe(false);
    fireEvent.click(forgetBtn);
    await waitFor(() => expect(forget).toHaveBeenCalledWith("changed.example.test", 22, "changed.example.test"));
    // after the forget the key is read again and has to be trusted by its own click
    expect(await screen.findByRole("button", { name: "Trust this key" })).toBeTruthy();
    expect(trust).not.toHaveBeenCalled();
  });

  it("shows an unreadable host key as an alert with a way to read it again", async () => {
    await toHostKey("unreachable.example.test");
    expect((await screen.findByText(/could not be read/)).getAttribute("role")).toBe("alert");
    expect(screen.getByRole("button", { name: "Read again" })).toBeTruthy();
  });

  it("generates a key and installs it with a one-time password that is cleared, never shown and never retried", async () => {
    await toCredentials();
    const install = vi.spyOn(ipc.servers, "keyInstall");
    const keygen = vi.spyOn(ipc.servers, "keygen");
    fireEvent.click(screen.getByRole("radio", { name: /Make a new key/ }));
    const pw = screen.getByLabelText("One-time password") as HTMLInputElement;
    expect(pw.type).toBe("password");
    expect(pw.getAttribute("autocomplete")).toBe("off");
    expect((screen.getByRole("button", { name: "Sign in and check" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.input(pw, { target: { value: WRONG } });
    click("Sign in and check");
    // one attempt, it failed: back on the step, the field is empty, the message does not carry the password, nothing was retried
    const alert = await screen.findByText(/This step failed/);
    expect(alert.getAttribute("role")).toBe("alert");
    expect(install).toHaveBeenCalledTimes(1);
    expect(install).toHaveBeenCalledWith(expect.any(String), WRONG);
    expect((screen.getByLabelText("One-time password") as HTMLInputElement).value).toBe("");
    expect(document.body.textContent).not.toContain(WRONG);
    expect(screen.getByText(/One login attempt was made and nothing was retried/)).toBeTruthy();
    await new Promise((r) => setTimeout(r, 30));
    expect(install).toHaveBeenCalledTimes(1);
    // the person presses the button again: a second, explicit attempt, with the key made only once
    fireEvent.input(screen.getByLabelText("One-time password"), { target: { value: RIGHT } });
    click("Sign in and check");
    await screen.findByRole("heading", { name: "The server is connected" });
    expect(install).toHaveBeenCalledTimes(2);
    expect(keygen).toHaveBeenCalledTimes(1);
    expect(document.body.textContent).not.toContain(RIGHT);
  });

  it("remembers a password only after the warning is acknowledged, with one attempt and the less safe wording", async () => {
    await toCredentials();
    const set = vi.spyOn(ipc.servers, "passwordSet");
    fireEvent.click(screen.getByRole("radio", { name: /Remember a password/ }));
    expect(screen.getByText(/Any program that runs as you and gets keychain access can read it/)).toBeTruthy();
    expect(screen.getByText(/never for sudo and never typed into a terminal/)).toBeTruthy();
    const go = screen.getByRole("button", { name: "Sign in and check" }) as HTMLButtonElement;
    fireEvent.input(screen.getByLabelText("Password"), { target: { value: WRONG } });
    expect(go.disabled).toBe(true);
    fireEvent.click(screen.getByRole("checkbox", { name: /less safe than a key/ }));
    expect(go.disabled).toBe(false);
    fireEvent.click(go);
    expect((await screen.findByText(/This step failed/)).getAttribute("role")).toBe("alert");
    expect(set).toHaveBeenCalledTimes(1);
    expect((screen.getByLabelText("Password") as HTMLInputElement).value).toBe("");
    expect(document.body.textContent).not.toContain(WRONG);
    fireEvent.input(screen.getByLabelText("Password"), { target: { value: RIGHT } });
    click("Sign in and check");
    await screen.findByRole("heading", { name: "The server is connected" });
    expect(screen.getByText(/saved password \(less safe\)/)).toBeTruthy();
  });

  it("on Windows offers no remembered password and shows the install command instead of asking for a password", async () => {
    mock.setPlatform("windows");
    await toCredentials();
    const install = vi.spyOn(ipc.servers, "keyInstall");
    expect(screen.queryByRole("radio", { name: /Remember a password/ })).toBeNull();
    fireEvent.click(screen.getByRole("radio", { name: /Make a new key/ }));
    expect(screen.queryByLabelText("One-time password")).toBeNull();
    expect(screen.getByText(/Passwords are not available on this system/)).toBeTruthy();
    click("Making the key");
    expect(await screen.findByText("Install the key from your own terminal")).toBeTruthy();
    expect(screen.getByLabelText("Install the key from your own terminal").textContent).toContain("authorized_keys");
    click("I ran it, check the connection");
    await screen.findByRole("heading", { name: "The server is connected" });
    expect(install).not.toHaveBeenCalled();
  });
});

describe("keyboard and focus", () => {
  it("submits the address step with Enter and shows one message per bad field", async () => {
    await open();
    click("Add server");
    await dialog();
    type("Address", "-bad");
    fireEvent.submit(screen.getByLabelText("Name").closest("form")!);
    expect(await screen.findByText("Give the server a name.")).toBeTruthy();
    expect(screen.getByText(/Enter a host name or IP address/)).toBeTruthy();
    expect(screen.getByLabelText("Address").getAttribute("aria-invalid")).toBe("true");
  });

  it("starts in the name field, then puts focus on the new step's heading once, not in a field", async () => {
    await open();
    click("Add server");
    await dialog();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("Name")));
    type("Name", "New box");
    type("Address", "new.example.test");
    type("User", "dev");
    click("Read host key");
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("heading", { name: "Is this the right server?" })));
  });

  it("Escape cancels and takes back the entry the wizard made; every control is reachable by Tab", async () => {
    await toCredentials();
    const remove = vi.spyOn(ipc.servers, "remove");
    expect(screen.getByRole("listitem", { name: "New box" })).toBeTruthy();
    for (const el of screen.getAllByRole("radio")) expect(el.getAttribute("tabindex")).not.toBe("-1");
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(remove).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("listitem", { name: "New box" })).toBeNull();
  });
});

describe("the server card", () => {
  it("shows the auth badge, the host key and a Switch to key action for a password server", async () => {
    await open();
    expect(card("Build server").getByText("Key login")).toBeTruthy();
    const fp = card("Build server").getByTestId("card-fingerprint");
    expect(fp.textContent).toContain("…");
    expect(fp.getAttribute("title")).toMatch(/^SHA256:/);
    expect(card("GPU box").getByText("Password login (less safe)")).toBeTruthy();
    const sw = vi.spyOn(ipc.servers, "switchToKey");
    fireEvent.click(card("GPU box").getByRole("button", { name: "Switch to key" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Switch to key" }));
    await waitFor(() => expect(sw).toHaveBeenCalledWith("gpu-box"));
    await waitFor(() => expect(card("GPU box").getByText("Key login")).toBeTruthy());
  });

  it("Needs sign-in: stops at the chip, offers Sign in again, and one wrong password is one attempt", async () => {
    await open();
    mock.setState("gpu-box", "needsSignIn");
    await waitFor(() => expect(card("GPU box").getByText("Needs sign-in")).toBeTruthy());
    expect(card("GPU box").getByText(/Background connections to this server are paused/)).toBeTruthy();
    const set = vi.spyOn(ipc.servers, "passwordSet");
    fireEvent.click(card("GPU box").getByRole("button", { name: "Sign in again" }));
    const d = await dialog();
    expect(d.getByRole("heading", { name: "How do you sign in?" })).toBeTruthy();
    expect(screen.queryByRole("radio", { name: /existing key or agent/ })).toBeNull();
    fireEvent.input(screen.getByLabelText("Password"), { target: { value: WRONG } });
    fireEvent.click(screen.getByRole("checkbox", { name: /less safe than a key/ }));
    click("Sign in and check");
    expect(await screen.findByText(/This step failed/)).toBeTruthy();
    expect(set).toHaveBeenCalledTimes(1);
    expect(document.body.textContent).not.toContain(WRONG);
    fireEvent.input(screen.getByLabelText("Password"), { target: { value: RIGHT } });
    click("Sign in and check");
    await screen.findByRole("heading", { name: "The server is connected" });
    click("Done");
    await waitFor(() => expect(card("GPU box").queryByText("Needs sign-in")).toBeNull());
  });

  it("Host key changed: Review shows both keys, never auto-replaces, and trusting needs the forget and a new click", async () => {
    await open();
    mock.setState("build-server", "hostKeyChanged");
    await waitFor(() => expect(card("Build server").getByText("Host key changed")).toBeTruthy());
    const trust = vi.spyOn(ipc.servers, "hostKeyTrust");
    fireEvent.click(card("Build server").getByRole("button", { name: "Review host key" }));
    const d = await dialog();
    expect(await d.findByText("Saved key")).toBeTruthy();
    expect(d.getByText("Key the server offers now")).toBeTruthy();
    expect(d.queryByRole("button", { name: "Trust this key" })).toBeNull();
    fireEvent.input(d.getByLabelText(/Type the host name build1/), { target: { value: "build1" } });
    fireEvent.click(d.getByRole("button", { name: "Forget saved key" }));
    fireEvent.click(await d.findByRole("button", { name: "Trust this key" }));
    await waitFor(() => expect(trust).toHaveBeenCalledTimes(1));
  });

  it("Unreachable: shows a Test again action, and the known-hosts fallback warning is never silent", async () => {
    await open();
    mock.setState("old-box", "unreachable");
    mock.setWarnings(["knownHostsFallback"]);
    await waitFor(() => expect(card("Old box").getByRole("button", { name: "Test again" })).toBeTruthy());
    expect(card("Old box").getByText("The server could not be reached.")).toBeTruthy();
    expect(await within(screen.getByRole("listitem", { name: "Build server" })).findByText(/could not use its own host key file/)).toBeTruthy();
  });
});
