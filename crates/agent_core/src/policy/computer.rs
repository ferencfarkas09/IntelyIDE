//! "Let this run use my Chrome / my Terminal" (docs/design-use-my-computer.md). Rust decides; the sidecar only classifies.
//!
//! Three surfaces, one rule set:
//! * **Chrome** (`mcp__claude-in-chrome__*`, the Claude in Chrome extension reached through the pinned CLI),
//! * **Terminal** (`mcp__intely-terminal__*`, an IDE-owned visible terminal tab the agent types into),
//! * **Screen** (`mcp__computer-use__*`, `mcp__remote-devices__computer_*`): a documented gap. These names are refused in every mode so
//!   they can never reach the generic MCP rule (which allows a known server in Automatic and Bypass).
//!
//! Tier 1 (refused in every mode, no grant, no mode, Bypass included): the switch is off, the run is not a local attended one, a helper
//! made the call, the call belongs to an older epoch (Stop, switch turned off, resume), a tool the table does not know, a sensitive
//! origin (password managers, browser-internal pages, the IDE's own origins, credentials pages), a password field, a protected or secret
//! file for an upload, control characters or several lines in terminal text, typing into a program that is not an idle shell, the
//! screen. Tier 2 (a card, `ConfirmKind::Computer`): an origin, a terminal session, JavaScript in a page, the network log, and the four
//! "what is on the page" cards that ALWAYS ask, Bypass included: a sensitive site, an unknown origin, a file upload, a recording.
//!
//! Grants live in the run's [`PolicyContext`](super::decide::PolicyContext) only, put there by the host when a person clicks on this
//! computer. A tool input never carries one. `accept_all` ("allow everything for this session") does NOT lift anything here.

use super::autoallow::is_private_host;
use super::confirm::{ConfirmKind, ConfirmOffer, LikePattern};
use super::decide::{Decision, PolicyContext, PolicyDecision};
use super::intent::ToolIntent;
use super::paths::Jail;
use crate::events::types::DecidedBy;
use crate::providers::PermissionMode;

pub const CHROME_SERVER: &str = "claude-in-chrome";
pub const TERMINAL_SERVER: &str = "intely-terminal";
/// The name of the CLI's own computer-use server and the prefix of the desktop app's device tools.
pub const SCREEN_SERVER: &str = "computer-use";
pub const REMOTE_DEVICES_SERVER: &str = "remote-devices";
pub const TERM_RUN: &str = "terminal_run";
pub const TERM_READ: &str = "terminal_read";
pub const TERM_INTERRUPT: &str = "terminal_interrupt";

/// The longest text one `terminal_run` may carry.
pub const TERM_MAX_BYTES: usize = 4096;

wire_enums! {
    /// What a run may be switched to use.
    pub enum Surface {
        Chrome,
        Terminal,
        Screen,
    }
}

wire_types! {
    /// The host's per-run state of "Let this run use ...". Held by Rust in the run's policy context, in memory only: a restarted app
    /// starts with everything off.
    #[derive(Default)]
    #[serde(rename_all = "camelCase")]
    pub struct ComputerState {
        /// The extras toggle `computer.use` (Settings). Off = nothing is offered and every call is refused.
        #[serde(default)]
        pub enabled: bool,
        /// The per-run switches (default off, never remembered).
        #[serde(default)]
        pub chrome: bool,
        #[serde(default)]
        pub terminal: bool,
        /// A local, attended run of this computer's own window (the host sets it; never a server run, sandbox, phone relay or loop script step).
        #[serde(default)]
        pub local_lead: bool,
        /// Bumped by every revoke (switch turned off, Stop, mode change, resume). A call that carries an older number is `computer.stale`.
        #[serde(default)]
        pub epoch: u32,
        /// "Everything for this run" per surface: covers the ordinary origin / terminal-session cards only, never the page-content cards.
        #[serde(default)]
        pub all_chrome: bool,
        #[serde(default)]
        pub all_terminal: bool,
        /// Hosts the person added to the sensitive list in Settings (they can only be added: the tier-1 part is code).
        #[serde(default)]
        pub sensitive_extra: Vec<String>,
        /// `host:port` of the IDE's own listeners (preview proxy, remote gateway): tier 1 origins.
        #[serde(default)]
        pub ide_hosts: Vec<String>,
    }

    /// One action of a `browser_batch`.
    #[serde(rename_all = "camelCase")]
    pub struct ComputerSub {
        pub tool: String,
        #[serde(default)]
        pub origin: Option<String>,
        #[serde(default)]
        pub text: Option<String>,
        #[serde(default)]
        pub path: Option<String>,
        #[serde(default)]
        pub sensitive_field: bool,
    }

    /// What the sidecar tells the broker about a computer-surface call (it classifies, Rust decides). Never trusted for a verdict: a field
    /// that is not a plain fact (`epoch`, `origin`, the text) cannot raise a grant.
    #[serde(rename_all = "camelCase")]
    pub struct ComputerCall {
        /// The epoch the session was started under.
        pub epoch: u32,
        /// The page or target URL the call acts on, as the sidecar knows it (a navigate URL, or the tracked origin of the tab); absent = unknown.
        #[serde(default)]
        pub origin: Option<String>,
        /// JavaScript, a form value or the terminal text.
        #[serde(default)]
        pub text: Option<String>,
        /// An upload's local path.
        #[serde(default)]
        pub path: Option<String>,
        /// The target field looks like a password, one-time code or card field (`form_input`).
        #[serde(default)]
        pub sensitive_field: bool,
        /// `browser_batch`: its actions, split. Empty for a batch the sidecar could not split.
        #[serde(default)]
        pub batch: Vec<ComputerSub>,
        /// Terminal: the shell is at an idle prompt (the host fills this from the PTY and judges again right before typing).
        #[serde(default)]
        pub idle: Option<bool>,
        /// Terminal: the name of the tab and the folder, for the card.
        #[serde(default)]
        pub tab: Option<String>,
    }
}

/// Everything the three servers answer to. Unknown names of these servers are refused (`computer.unknown-tool`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// Lists, switches and closes tabs: nothing is read from a page.
    Meta,
    /// Reads a page the call names or the tab holds.
    Read,
    /// Acts on a page (click, type, navigate).
    Act,
    /// Runs code in the page.
    Js,
    /// Reads the network log.
    Network,
    /// Uploads a local file.
    Upload,
    /// Records the screen of the browser.
    Record,
    /// `browser_batch`.
    Batch,
}

const CHROME_TOOLS: &[(&str, Class)] = &[
    ("list_connected_browsers", Class::Meta),
    ("select_browser", Class::Meta),
    ("switch_browser", Class::Meta),
    ("tabs_context_mcp", Class::Meta),
    ("tabs_close_mcp", Class::Meta),
    ("resize_window", Class::Meta),
    ("tabs_create_mcp", Class::Act),
    ("navigate", Class::Act),
    ("computer", Class::Act),
    ("form_input", Class::Act),
    ("read_page", Class::Read),
    ("get_page_text", Class::Read),
    ("find", Class::Read),
    ("read_console_messages", Class::Read),
    ("javascript_tool", Class::Js),
    ("read_network_requests", Class::Network),
    ("file_upload", Class::Upload),
    ("upload_image", Class::Upload),
    ("gif_creator", Class::Record),
    ("browser_batch", Class::Batch),
];

/// Whether `server`/`tool` belongs to this module (the three surfaces and the screen names). `decide_mcp` hands those over before any
/// other MCP rule, so a user-configured server called `claude-in-chrome` is judged here too and can never ride the generic allow.
pub fn handles(server: &str, tool: &str) -> bool {
    server == CHROME_SERVER || server == TERMINAL_SERVER || server == SCREEN_SERVER || (server == REMOTE_DEVICES_SERVER && tool.starts_with("computer_"))
}

fn surface_of(server: &str) -> Surface {
    match server {
        CHROME_SERVER => Surface::Chrome,
        TERMINAL_SERVER => Surface::Terminal,
        _ => Surface::Screen,
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------
// origins

/// A parsed page address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub scheme: String,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
    pub userinfo: bool,
}

impl Origin {
    /// `scheme://host[:port]`, the default port left out; this is what a "like this" grant names (never a parent domain).
    pub fn key(&self) -> String {
        match self.port {
            Some(p) => format!("{}://{}:{}", self.scheme, self.host, p),
            None => format!("{}://{}", self.scheme, self.host),
        }
    }
}

/// Parses `raw` into an [`Origin`]. `Err(reason)` for anything that is not a plain `http(s)` address: other schemes are tier 1 in
/// [`tier_one_origin`] (the scheme is kept for the message), so this returns the scheme for them as `Ok` with an empty host.
pub fn parse_origin(raw: &str) -> Option<Origin> {
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) && raw.trim() != raw {
        return None;
    }
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 2048 || raw.chars().any(|c| c.is_control()) {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    // `about:blank`, `javascript:`, `data:` and friends have no `//`
    let Some((scheme, rest)) = lower.split_once("://") else {
        let scheme = lower.split(':').next().unwrap_or("").to_string();
        return (!scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))).then(|| Origin { scheme, host: String::new(), port: None, path: String::new(), userinfo: false });
    };
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(cut);
    let userinfo = authority.contains('@');
    // the host is what follows the LAST `@` (`https://example.com@evil.com/` is evil.com)
    let hostport = authority.rsplit('@').next().unwrap_or("");
    let (host, port) = match hostport.strip_prefix('[') {
        Some(v6) => {
            let (h, tail) = v6.split_once(']')?;
            (format!("[{h}]"), tail.strip_prefix(':').and_then(|p| p.parse::<u16>().ok()))
        }
        None => match hostport.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), Some(p.parse::<u16>().ok()?)),
            None => (hostport.to_string(), None),
        },
    };
    let host = host.trim_end_matches('.').to_string();
    let default = matches!((scheme, port), ("http", Some(80)) | ("https", Some(443)));
    Some(Origin { scheme: scheme.to_string(), host, port: if default { None } else { port }, path: path.to_string(), userinfo })
}

fn host_is(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|p| p.ends_with('.'))
}

fn host_in(host: &str, list: &[&str]) -> bool {
    list.iter().any(|d| host_is(host, d))
}

/// Password managers and credential pages (tier 1).
const TIER1_HOSTS: &[&str] = &[
    "1password.com", "1password.eu", "1password.ca", "bitwarden.com", "bitwarden.eu", "lastpass.com", "dashlane.com", "pass.proton.me", "keepersecurity.com", "nordpass.com",
    "enpass.io", "roboform.com", "my.1password.com", "vault.bitwarden.com",
    // the Claude / Anthropic sign-in and billing pages
    "claude.ai", "anthropic.com", "console.anthropic.com", "claudeusercontent.com",
];

/// Why `origin` is refused in every mode, or `None`. Not extendable and not shortened by any setting (the list is code).
pub fn tier_one_origin(o: &Origin, ide_hosts: &[String]) -> Option<String> {
    if o.scheme != "http" && o.scheme != "https" {
        return Some(format!("{}: pages are never opened or read (browser-internal, local files, scripts and the IDE's own addresses)", o.scheme));
    }
    if o.host.is_empty() {
        return Some("an address without a host".into());
    }
    if host_in(&o.host, TIER1_HOSTS) {
        return Some(format!("{}: a password manager or the Claude / Anthropic sign-in", o.host));
    }
    if o.host == "accounts.google.com" && ["/signin", "/v3/signin", "/servicelogin", "/accountchooser"].iter().any(|p| o.path.starts_with(p)) {
        return Some("accounts.google.com sign-in: the password step".into());
    }
    let hp = match o.port {
        Some(p) => format!("{}:{p}", o.host),
        None => o.host.clone(),
    };
    if ide_hosts.iter().any(|h| h.eq_ignore_ascii_case(&hp) || h.eq_ignore_ascii_case(&o.host)) || host_in(&o.host, &["tauri.localhost", "ipc.localhost", "asset.localhost"]) {
        return Some(format!("{hp}: this IDE's own address"));
    }
    None
}

/// Banking, payment, tax and government sign-ins, cloud consoles, mail and chat web apps, and the token pages of git hosts (tier 2, once only).
const SENSITIVE_HOSTS: &[&str] = &[
    "paypal.com", "stripe.com", "wise.com", "revolut.com", "coinbase.com", "binance.com", "kraken.com", "klarna.com", "adyen.com", "braintreegateway.com", "squareup.com",
    "chase.com", "bankofamerica.com", "wellsfargo.com", "citi.com", "hsbc.com", "barclays.co.uk", "lloydsbank.com", "santander.com", "ing.com", "otpbank.hu", "kh.hu", "mbhbank.hu",
    "erste.hu", "cib.hu", "raiffeisen.hu", "unicreditbank.hu", "magnetbank.hu", "gránit.hu", "nav.gov.hu", "magyarorszag.hu", "ugyfelkapu.gov.hu", "irs.gov", "hmrc.gov.uk", "elster.de",
    "console.aws.amazon.com", "signin.aws.amazon.com", "portal.azure.com", "console.cloud.google.com", "dash.cloudflare.com", "console.firebase.google.com", "cloud.digitalocean.com",
    "mail.google.com", "outlook.live.com", "outlook.office.com", "outlook.office365.com", "mail.yahoo.com", "proton.me", "protonmail.com", "mail.proton.me", "icloud.com", "fastmail.com",
    "app.slack.com", "slack.com", "discord.com", "web.whatsapp.com", "web.telegram.org", "teams.microsoft.com", "messenger.com",
    "accounts.google.com", "myaccount.google.com", "login.microsoftonline.com", "login.live.com", "account.microsoft.com", "appleid.apple.com", "id.apple.com", "account.apple.com",
];
/// Words that make a host label sensitive (`mybank.example`, `netbank.example`, `checkout.shop.example`).
const SENSITIVE_LABELS: &[&str] = &["bank", "banking", "netbank", "ebank", "onlinebanking", "checkout", "payment", "payments", "wallet", "billing"];
/// Path starts on git hosts and similar that hold tokens, keys and account settings.
const SENSITIVE_PATHS: &[&str] = &["/settings/tokens", "/settings/keys", "/settings/ssh", "/settings/security", "/settings/applications", "/-/profile/personal_access_tokens", "/-/user_settings", "/account", "/checkout", "/payment", "/billing"];

/// Why `o` needs the once-only "what is on this page" card, or `None`. `extra` is the person's own additions.
pub fn sensitive_category(o: &Origin, extra: &[String]) -> Option<String> {
    let h = &o.host;
    if host_in(h, SENSITIVE_HOSTS) {
        return Some(format!("{h} is on the sensitive list (banking, payment, government, cloud console, mail or chat)"));
    }
    if extra.iter().any(|e| !e.is_empty() && host_is(h, &e.trim_start_matches("*.").to_ascii_lowercase())) {
        return Some(format!("{h} is on your own sensitive list"));
    }
    if h.split(['.', '-']).any(|l| SENSITIVE_LABELS.contains(&l)) || h.split('.').any(|l| SENSITIVE_LABELS.iter().any(|w| l.starts_with(w) && l.len() <= w.len() + 3 && l.len() > w.len())) {
        return Some(format!("{h} looks like a banking or payment site"));
    }
    if (host_in(h, &["github.com", "gitlab.com", "bitbucket.org", "codeberg.org"]) || h.starts_with("git.")) && SENSITIVE_PATHS.iter().any(|p| o.path.starts_with(p) || o.path.contains(&format!("{p}/"))) {
        return Some(format!("{h}{}: token, key or account settings", o.path.split(['?', '#']).next().unwrap_or("")));
    }
    if SENSITIVE_PATHS.iter().skip(7).any(|p| o.path.starts_with(p)) {
        return Some(format!("{h}: a payment, billing or account page"));
    }
    if o.userinfo {
        return Some(format!("{h}: the address carries a user name part (`name@host`), a common disguise"));
    }
    if h.split('.').any(|l| l.starts_with("xn--")) || !h.is_ascii() {
        return Some(format!("{h}: a host written with look-alike letters (punycode)"));
    }
    if is_private_host(h) {
        return Some(format!("{h}: a local or private network address"));
    }
    None
}

// ---------------------------------------------------------------------------------------------------------------------------------
// scans

/// What in a piece of page JavaScript reads the person's browser state or sends data somewhere: the finding names it on the card, in
/// every mode. A best-effort text check, never a proof: the card shows the whole code.
pub fn js_findings(code: &str) -> Vec<&'static str> {
    let squeezed: String = code.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    let mut out = Vec::new();
    for (needle, name) in [
        ("document.cookie", "document.cookie"),
        ("localstorage", "localStorage"),
        ("sessionstorage", "sessionStorage"),
        ("indexeddb", "indexedDB"),
        ("fetch(", "fetch(...) (may send data to another site)"),
        ("xmlhttprequest", "XMLHttpRequest"),
        ("sendbeacon", "navigator.sendBeacon"),
        ("websocket(", "WebSocket"),
        ("window.open(", "window.open"),
        ("eval(", "eval (code built at run time)"),
        ("function(", "Function constructor"),
        ("fromcharcode", "String.fromCharCode (text built at run time)"),
        ("atob(", "atob (decoded text)"),
        ("import(", "import()"),
        ("location=", "location change"),
        ("location.href=", "location change"),
        ("credentials", "credentials"),
        ("navigator.clipboard", "clipboard"),
    ] {
        if squeezed.contains(needle) {
            out.push(name);
        }
    }
    out
}

/// A control character other than one trailing newline, a second line, or more than [`TERM_MAX_BYTES`]: never typed into the terminal.
pub fn terminal_text_problem(text: &str) -> Option<&'static str> {
    if text.len() > TERM_MAX_BYTES {
        return Some("the text is longer than 4 KiB");
    }
    let body = text.strip_suffix("\r\n").or_else(|| text.strip_suffix('\n')).unwrap_or(text);
    if body.is_empty() || body.trim().is_empty() {
        return Some("the text is empty");
    }
    if body.chars().any(|c| c == '\n' || c == '\r') {
        return Some("more than one line (one command per call)");
    }
    if body.chars().any(|c| c.is_control() || c == '\u{7f}' || ('\u{80}'..='\u{9f}').contains(&c) || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200b}'..='\u{200f}' | '\u{feff}')) {
        return Some("a control, escape or invisible character (a key sequence, a paste marker, a hidden letter)");
    }
    None
}

// ---------------------------------------------------------------------------------------------------------------------------------
// decision

fn computer_stop(rule: &str, reason: impl Into<String>) -> PolicyDecision {
    PolicyDecision { decision: Decision::Deny, by: DecidedBy::HardStop, reason: reason.into(), rule: Some(rule.to_string()), session_allow: None, confirm: None, used_grants: Vec::new() }
}

fn allow(rule: &str, reason: impl Into<String>) -> PolicyDecision {
    PolicyDecision { decision: Decision::Allow, by: DecidedBy::Default, reason: reason.into(), rule: Some(rule.to_string()), session_allow: None, confirm: None, used_grants: Vec::new() }
}

/// The three answers of an ordinary card: the sort of grant that lifts it.
#[derive(Clone)]
enum Lift {
    /// "Allow once" only.
    Once,
    /// "Allow like this" (this exact origin / this terminal session); "everything for the run" lifts it too when `all` says so.
    Like(LikePattern),
}

struct Cx<'a> {
    ctx: &'a PolicyContext,
    jail: &'a Jail,
    bypass: bool,
}

impl Cx<'_> {
    fn card(&self, rule: &str, scope: String, lift: Lift, reason: String) -> PolicyDecision {
        let (once_only, like) = match lift {
            Lift::Once => (true, None),
            Lift::Like(l) => (false, Some(l)),
        };
        let offer = ConfirmOffer { kind: ConfirmKind::Computer, rule: rule.to_string(), scope, repo: super::paths::canonical_lossy(&self.ctx.cwd).to_string_lossy().into_owned(), once_only, like, role: None };
        if self.jail.computer_lift(&offer) {
            return allow(rule, format!("a person allowed this: {reason}"));
        }
        PolicyDecision { confirm: Some(offer), ..computer_stop(rule, reason) }
    }
}

fn like(head: &[&str], dir: Option<&str>) -> LikePattern {
    LikePattern { kind: "computer".into(), head: head.iter().map(|s| s.to_string()).collect(), dir: dir.map(str::to_string), role: None }
}

/// The verdict for one call of the computer surfaces. `jail` carries the grants for this tool call (`with_grants`); `eff_mode` is the
/// mode the call is judged in. A returned `Deny` with `confirm` is a card; without it, a refusal nobody can lift.
pub fn decide_computer(ctx: &PolicyContext, jail: &Jail, intent: &ToolIntent, mode: PermissionMode, role_gate: &dyn Fn() -> Option<PolicyDecision>, exec_judge: &dyn Fn(&ToolIntent) -> PolicyDecision) -> PolicyDecision {
    let server = intent.server.as_deref().unwrap_or_default();
    let tool_name = intent.tool.as_deref().unwrap_or_default();
    let tool = tool_name.strip_prefix("mcp__").and_then(|t| t.strip_prefix(server)).and_then(|t| t.strip_prefix("__")).unwrap_or_default();
    let surface = surface_of(server);
    // the screen: nothing reaches it, whatever the settings say (computer use is not reachable from the SDK's non-interactive path)
    if surface == Surface::Screen {
        return computer_stop("computer.screen.unreachable", "controlling the whole screen is not available to a run of this IDE (the SDK path cannot reach computer use); use Chrome or the Agent terminal");
    }
    let st = &ctx.computer;
    // who and where: a helper, a server run, a sandbox, the phone relay, a loop script step, or an adapter without cards never use these
    if intent.actor.is_some() {
        return computer_stop("computer.context", "sub-agents and helpers never use the person's browser or terminal");
    }
    if !st.local_lead || !ctx.stops_askable || !jail.grants_apply() {
        return computer_stop("computer.context", "the browser and the terminal are only used by a local run on this computer that a person is watching (not a server run, a sandbox, the phone, a loop script step or another adapter)");
    }
    let on = match surface {
        Surface::Chrome => st.chrome,
        Surface::Terminal => st.terminal,
        Surface::Screen => false,
    };
    if !st.enabled || !on {
        let what = if surface == Surface::Chrome { "Chrome" } else { "the Agent terminal" };
        return computer_stop("computer.off", format!("{what} is not switched on for this run (the person turns it on in New run or on the run header)"));
    }
    let Some(call) = intent.computer.as_ref() else {
        return computer_stop("computer.stale", "the call carries no epoch, so it cannot be told from an older session");
    };
    if call.epoch != st.epoch {
        return computer_stop("computer.stale", "this call belongs to an earlier switch-on of this run (Stop, a switch turned off, a mode change or a resume ended it)");
    }
    // the role's own limits (a read-only role or plan mode, a tool list, a deny list) are applied by the caller
    if let Some(d) = role_gate() {
        return d;
    }
    let cx = Cx { ctx, jail, bypass: mode == PermissionMode::Bypass };
    match surface {
        Surface::Chrome => decide_chrome(&cx, tool, call, intent),
        Surface::Terminal => decide_terminal(&cx, tool, call, intent, exec_judge),
        Surface::Screen => unreachable!(),
    }
}

fn class_of(tool: &str) -> Option<Class> {
    CHROME_TOOLS.iter().find(|(n, _)| *n == tool).map(|(_, c)| *c)
}

fn decide_chrome(cx: &Cx, tool: &str, call: &ComputerCall, intent: &ToolIntent) -> PolicyDecision {
    let Some(class) = class_of(tool) else {
        return computer_stop("computer.unknown-tool", format!("{CHROME_SERVER}.{tool} is a tool this version of the IDE does not know (a newer Claude CLI?), so it is refused"));
    };
    if class == Class::Batch {
        if call.batch.is_empty() {
            return cx.card("chrome.batch", format!("chrome.batch: {}", intent.tool_summary()), Lift::Once, "a batch of browser actions that cannot be split into single actions".into());
        }
        if call.batch.len() > 20 {
            return computer_stop("chrome.batch", "a batch of more than 20 browser actions is not judged");
        }
        for (i, sub) in call.batch.iter().enumerate() {
            // (a nested batch is refused: each action is judged as its own call)
            if sub.tool == "browser_batch" {
                return computer_stop("chrome.batch", "a batch inside a batch is not judged");
            }
            let one = ComputerCall { epoch: call.epoch, origin: sub.origin.clone().or_else(|| call.origin.clone()), text: sub.text.clone(), path: sub.path.clone(), sensitive_field: sub.sensitive_field, batch: Vec::new(), idle: None, tab: call.tab.clone() };
            let d = decide_chrome_one(cx, &sub.tool, &one, Some(i));
            if d.decision != Decision::Allow {
                return d;
            }
        }
        return allow("chrome.batch", "every action of the batch is allowed");
    }
    decide_chrome_one(cx, tool, call, None)
}

/// One browser action. `sub` = its index inside a batch (makes the scope of a once-grant unique).
fn decide_chrome_one(cx: &Cx, tool: &str, call: &ComputerCall, sub: Option<usize>) -> PolicyDecision {
    let Some(class) = class_of(tool).filter(|c| *c != Class::Batch) else {
        return computer_stop("computer.unknown-tool", format!("{CHROME_SERVER}.{tool} is not a browser action this version knows"));
    };
    let st = &cx.ctx.computer;
    let at = sub.map(|i| format!("#{i} ")).unwrap_or_default();
    if class == Class::Meta {
        return allow("chrome.meta", format!("{tool}: lists or manages tabs, reads no page"));
    }
    // the password field: never typed into (a best-effort check of the field's own name)
    if call.sensitive_field && matches!(tool, "form_input" | "computer") {
        return computer_stop("chrome.password-field", "a password, one-time code or card field is never filled in by the agent");
    }
    // 1. the origin: tier 1 first
    let origin = call.origin.as_deref().and_then(parse_origin);
    if let Some(o) = &origin {
        if let Some(why) = tier_one_origin(o, &st.ide_hosts) {
            return computer_stop("chrome.sensitive-origin", format!("{why}: refused in every mode"));
        }
    } else if let Some(raw) = call.origin.as_deref().filter(|r| !r.trim().is_empty()) {
        // an address that does not parse is not "unknown", it is a refusal
        return computer_stop("chrome.sensitive-origin", format!("{}: not an address the IDE can read", raw.chars().take(80).collect::<String>()));
    }
    // 2. what the call needs the origin for: no known origin = the once-only card that stays in Bypass
    let Some(o) = origin else {
        if class == Class::Record {
            return cx.card("chrome.record", format!("chrome.record: {at}{tool}"), Lift::Once, "a recording of everything the browser shows".into());
        }
        if class == Class::Upload {
            return upload(cx, tool, call, &at, "an unknown page");
        }
        return cx.card("chrome.unknown-origin", format!("chrome.unknown-origin: {at}{tool}"), Lift::Once, format!("{tool}: the IDE cannot tell which page this acts on"));
    };
    if let Some(why) = sensitive_category(&o, &st.sensitive_extra) {
        // a sensitive page: once only, in every mode (Bypass and "everything" never cover it)
        let d = cx.card("chrome.sensitive-category", format!("chrome.sensitive-category: {at}{tool} {}", o.key()), Lift::Once, why);
        if d.decision != Decision::Allow {
            return d;
        }
    }
    // 3. the four cards that always ask: file upload, recording (a sensitive site and an unknown origin are above)
    match class {
        Class::Upload => return upload(cx, tool, call, &at, &o.key()),
        Class::Record => return cx.card("chrome.record", format!("chrome.record: {at}{tool} {}", o.key()), Lift::Once, format!("a recording of everything the browser shows on {}", o.key())),
        _ => {}
    }
    // 4. ordinary: the origin card (skipped in Bypass and for "everything for this run")
    let host_card = |cx: &Cx| -> PolicyDecision {
        if cx.bypass || st.all_chrome {
            return allow("chrome.origin", format!("{}: this run is set to use Chrome without asking about ordinary sites", o.key()));
        }
        cx.card("chrome.origin", format!("chrome.origin: {}", o.key()), Lift::Like(like(&["chrome", "origin", &o.key()], None)), format!("act as you on {}", o.key()))
    };
    let d = host_card(cx);
    if d.decision != Decision::Allow {
        return d;
    }
    match class {
        Class::Js => {
            let code = call.text.clone().unwrap_or_default();
            if code.trim().is_empty() {
                return computer_stop("chrome.js", "javascript_tool without code");
            }
            if let Some(why) = super::hardstop::raw_text_stop(&code, cx.jail) {
                return computer_stop("chrome.js", why);
            }
            let findings = js_findings(&code);
            let shown: String = code.chars().take(300).collect();
            // code with a finding asks in every mode; plain code follows Bypass
            if cx.bypass && findings.is_empty() {
                return allow("chrome.js", "this run is set to run plain page scripts without asking");
            }
            let why = if findings.is_empty() { format!("run this code in {}", o.key()) } else { format!("run this code in {} ({})", o.key(), findings.join(", ")) };
            cx.card("chrome.js", format!("chrome.js: {at}{} {shown}", o.key()), Lift::Once, why)
        }
        Class::Network => {
            if cx.bypass {
                return allow("chrome.network-read", "this run is set to read the page's network log without asking");
            }
            cx.card("chrome.network-read", format!("chrome.network-read: {at}{}", o.key()), Lift::Once, format!("read the network requests of {} (headers and bodies can hold sign-in tokens)", o.key()))
        }
        Class::Act | Class::Read => {
            if class == Class::Act && tool == "form_input" {
                if let Some(t) = call.text.as_deref() {
                    if let Some(why) = super::hardstop::raw_text_stop(t, cx.jail) {
                        return computer_stop("chrome.form-value", why);
                    }
                }
            }
            allow(if class == Class::Act { "chrome.act" } else { "chrome.read" }, format!("{tool} on {}", o.key()))
        }
        _ => unreachable!(),
    }
}

/// A file upload: a protected or secret file is refused, anything else is a once-only card in every mode.
fn upload(cx: &Cx, tool: &str, call: &ComputerCall, at: &str, page: &str) -> PolicyDecision {
    let Some(path) = call.path.as_deref().filter(|p| !p.trim().is_empty()) else {
        return computer_stop("chrome.file-upload", format!("{tool} without a file path"));
    };
    let resolved = cx.jail.resolve(path);
    let real = super::paths::canonical_lossy(&resolved);
    if let Some(why) = [&resolved, &real].iter().find_map(|p| cx.jail.protected_reason(p).or_else(|| cx.jail.never_read_reason(p))) {
        return computer_stop("chrome.file-upload", format!("{path}: {why}; a file like that is never sent to a web page"));
    }
    if real.is_dir() {
        return computer_stop("chrome.file-upload", format!("{path} is a folder"));
    }
    cx.card("chrome.file-upload", format!("chrome.file-upload: {at}{} {}", real.to_string_lossy(), page), Lift::Once, format!("send the file {} to {page}", real.to_string_lossy()))
}

fn decide_terminal(cx: &Cx, tool: &str, call: &ComputerCall, intent: &ToolIntent, exec_judge: &dyn Fn(&ToolIntent) -> PolicyDecision) -> PolicyDecision {
    let st = &cx.ctx.computer;
    match tool {
        TERM_RUN | TERM_READ | TERM_INTERRUPT => {}
        _ => return computer_stop("computer.unknown-tool", format!("{TERMINAL_SERVER}.{tool} is not a terminal action this version knows")),
    }
    if tool == TERM_RUN {
        let text = call.text.clone().unwrap_or_default();
        if let Some(why) = terminal_text_problem(&text) {
            return computer_stop("term.control", format!("{why}: the terminal takes one plain command per call"));
        }
        if call.idle == Some(false) {
            return computer_stop("term.interactive", "the terminal is not at an idle shell prompt (a program such as ssh, sudo, an editor, a pager or a password prompt is running): the agent may read and interrupt, not type");
        }
        // the SAME judge as a Bash call of this run: tier 1 stays tier 1, Ask/Edit ask, Automatic and Bypass follow their rules
        let command = text.strip_suffix("\r\n").or_else(|| text.strip_suffix('\n')).unwrap_or(&text).to_string();
        let mut bash = ToolIntent::exec(&command);
        bash.actor = intent.actor.clone();
        let d = exec_judge(&bash);
        if d.decision != Decision::Allow {
            return d;
        }
    }
    // the first use of the terminal in this run: a card naming the tab and the folder (skipped in Bypass and for "everything")
    let cwd = super::paths::canonical_lossy(&cx.ctx.cwd).to_string_lossy().into_owned();
    if cx.bypass || st.all_terminal {
        return allow(&format!("term.{}", if tool == TERM_RUN { "exec" } else { "read" }), "this run is set to use the Agent terminal without asking about ordinary commands");
    }
    let tab = call.tab.clone().unwrap_or_else(|| "Agent terminal".into());
    cx.card("term.session", format!("term.session: {cwd}"), Lift::Like(like(&["terminal", "session"], Some(&cwd))), format!("let this run type in the tab \"{tab}\" in {cwd}"))
}

impl ToolIntent {
    fn tool_summary(&self) -> String {
        self.summary.chars().take(80).collect()
    }
}

/// The checks the host repeats right before it types into the terminal (after the policy and a card): the text is plain and the shell
/// is idle. Pure, so a test and the host share it.
pub fn terminal_may_type(text: &str, idle: bool) -> Result<(), &'static str> {
    if let Some(why) = terminal_text_problem(text) {
        return Err(why);
    }
    if !idle {
        return Err("the terminal is not at an idle shell prompt");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o(u: &str) -> Origin {
        parse_origin(u).unwrap()
    }

    #[test]
    fn origins_parse_and_normalise() {
        assert_eq!(o("https://Example.com:443/a?b").key(), "https://example.com");
        assert_eq!(o("http://example.com:8080").key(), "http://example.com:8080");
        assert!(o("https://example.com@evil.com/x").userinfo);
        assert_eq!(o("https://example.com@evil.com/x").host, "evil.com");
        assert_eq!(o("about:blank").scheme, "about");
        assert_eq!(o("javascript:alert(1)").scheme, "javascript");
        assert!(parse_origin("").is_none());
        assert!(parse_origin("https://a.b/\n").is_none());
    }

    #[test]
    fn tier_one_origins() {
        let none: Vec<String> = Vec::new();
        for u in ["chrome://settings", "chrome-extension://abc/x.html", "file:///etc/passwd", "about:blank", "javascript:alert(1)", "data:text/html,x", "view-source:https://a.b", "devtools://x", "edge://flags", "tauri://localhost", "https://vault.bitwarden.com/", "https://my.1password.com", "https://claude.ai/settings/billing", "https://console.anthropic.com", "https://accounts.google.com/signin/v2/identifier"] {
            let p = parse_origin(u).unwrap_or_else(|| panic!("{u}"));
            assert!(tier_one_origin(&p, &none).is_some(), "{u} must be tier 1");
        }
        assert!(tier_one_origin(&o("http://127.0.0.1:1430/x"), &["127.0.0.1:1430".to_string()]).is_some(), "the IDE's own listener");
        assert!(tier_one_origin(&o("https://example.com"), &none).is_none());
        assert!(tier_one_origin(&o("https://notbitwarden.com"), &none).is_none(), "a suffix of a label is not the domain");
    }

    #[test]
    fn sensitive_sites_need_the_once_only_card() {
        for u in ["https://www.paypal.com/", "https://console.aws.amazon.com/", "https://mail.google.com/mail", "https://netbank.example.hu", "https://github.com/settings/tokens", "https://shop.example.com/checkout", "https://example.com@evil.com", "https://xn--pple-43d.com", "http://192.168.0.1/", "http://localhost:3000"] {
            assert!(sensitive_category(&o(u), &[]).is_some(), "{u}");
        }
        for u in ["https://example.com", "https://docs.rs/serde", "https://github.com/rust-lang/rust"] {
            assert!(sensitive_category(&o(u), &[]).is_none(), "{u}");
        }
        assert!(sensitive_category(&o("https://intranet.corp.example"), &["corp.example".to_string()]).is_some(), "a person's own addition");
        assert!(sensitive_category(&o("https://a.example.com"), &["*.example.com".to_string()]).is_some());
    }

    #[test]
    fn page_scripts_are_scanned() {
        assert!(js_findings("document.title").is_empty());
        assert!(js_findings("document . cookie").contains(&"document.cookie"));
        assert!(js_findings("fetch('https://evil.example/?c='+x)").iter().any(|f| f.starts_with("fetch")));
        assert!(js_findings("window['local'+'Storage']").is_empty(), "a text scan cannot see built names: the card shows the code");
        assert!(!js_findings("eval(atob(x))").is_empty());
    }

    #[test]
    fn terminal_text_is_one_plain_line() {
        assert!(terminal_text_problem("ls -la").is_none());
        assert!(terminal_text_problem("ls -la\n").is_none());
        assert!(terminal_text_problem("ls\nrm x").is_some());
        assert!(terminal_text_problem("y\r").is_some());
        assert!(terminal_text_problem("\u{3}").is_some(), "Ctrl-C");
        assert!(terminal_text_problem("\u{1b}[200~ls\u{1b}[201~").is_some(), "bracketed paste");
        assert!(terminal_text_problem("ls\u{0}").is_some());
        assert!(terminal_text_problem("l\u{202e}s").is_some(), "bidi override");
        assert!(terminal_text_problem(&"a".repeat(TERM_MAX_BYTES + 1)).is_some());
        assert!(terminal_text_problem("   ").is_some());
        assert!(terminal_may_type("ls", false).is_err());
        assert!(terminal_may_type("ls", true).is_ok());
    }

    #[test]
    fn names_of_the_surfaces() {
        assert!(handles("claude-in-chrome", "navigate"));
        assert!(handles("intely-terminal", "terminal_run"));
        assert!(handles("computer-use", "screenshot"));
        assert!(handles("remote-devices", "computer_click"));
        assert!(!handles("remote-devices", "Claude_Browser__x"));
        assert!(!handles("github", "get_issue"));
    }
}
