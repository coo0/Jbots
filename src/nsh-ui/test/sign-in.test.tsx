// The desktop sign-in (visual spec §4.1): in the app, like the browser and the
// phone. Continue sends the email code (`account_email_start`), the code step
// completes it (`account_email_verify`), then "{device} is ready". GitHub is the
// secondary option and the only one that opens the browser. Who is signed in
// is the backend's identity projection (`account_identity`): an email account
// shows its email, never its internal handle.
import { expect, open, test } from "nsh/test";
import { readAccountIdentity } from "../src/accountIdentity";
import { createBackend } from "./support";

const DESKTOP = { width: 1440, height: 900, platform: "macos" as const };
const FIXTURE = "./fixtures/signInFixture.tsx";
const HANDLE = "user-87b544d554494ceaa50e23d89550a954";

type Identity = { provider: string; accountId: string; displayName: string; initial: string } | null;

function accountHost(options: {
  rateLimited?: boolean;
  emailDeliveryFailed?: boolean;
  githubAuthorizationUrl?: string;
  transactionId?: string;
  pollIntervalSeconds?: number;
  pollStatuses?: string[];
  joinExpiresAt?: number;
  joinStartError?: string;
} = {}) {
  const base = createBackend();
  const invoke = base.handlers["openbitfun.invoke"];
  const calls: string[] = [];
  const requests: Array<{ action: string; request: unknown; raw?: unknown }> = [];
  let polls = 0;
  let identity: Identity = null;
  const ok = (value: unknown) => ({ ok: true, value, transport: "dev" });
  const fail = (error: string) => ({ ok: false, error });
  base.handlers["openbitfun.invoke"] = (data: unknown) => {
    const args = (data ?? {}) as { action?: string; request?: unknown; raw?: unknown };
    const action = args.action ?? "";
    calls.push(action);
    requests.push({ action, request: args.request, raw: args.raw });
    switch (action) {
      case "account_status":
        // The directory's account id is never what the shell shows.
        return ok(identity ? { logged_in: true, user_id: identity.accountId } : { logged_in: false, user_id: null });
      case "account_identity":
        return ok(identity);
      case "account_email_start":
        if (options.rateLimited) return fail("rate_limited: Too many verification requests.");
        if (options.emailDeliveryFailed) {
          return fail("unavailable: Could not send the verification email. Please try again later.");
        }
        return ok({ challengeId: "ch-1", email: "me@example.com", codeLength: 8, retryAfterSeconds: 60, expiresAt: null });
      case "account_email_verify": {
        const request = (args.request ?? {}) as { challengeId?: string; code?: string };
        if (request.code !== "12345678") return fail("invalid_code: The verification code is incorrect.");
        identity = { provider: "email", accountId: "email-7", displayName: "me@example.com", initial: "M" };
        return ok({ identity });
      }
      case "account_github_start":
        if (options.joinStartError) return fail(options.joinStartError);
        if (options.transactionId) {
          const request = (args.raw as { request?: { serverAddress?: string; accessKey?: string; deviceName?: string } } | undefined)?.request;
          if (!request?.serverAddress || !request.accessKey || !request.deviceName) {
            return fail("Missing device-group start request");
          }
        }
        return ok({
          transactionId: options.transactionId ?? "txn-1",
          authorizationUrl: options.githubAuthorizationUrl ??
            (options.transactionId ? undefined : "https://github.com/login/oauth/authorize?state=1"),
          expiresAt: options.joinExpiresAt ?? Math.floor(Date.now() / 1000) + 300,
          pollIntervalSeconds: options.pollIntervalSeconds ?? (options.transactionId ? 60 : 5),
        });
      case "account_github_poll": {
        const status = options.pollStatuses?.[polls] ?? (polls === 0 ? "pending" : "authorized");
        polls += 1;
        if (status === "authorized") {
          identity = options.transactionId
            ? { provider: "device_group", accountId: "group-42", displayName: "Team devices", initial: "T" }
            : { provider: "github", accountId: "42", displayName: "octocat", initial: "O" };
        }
        return ok({ status });
      }
      case "account_logout":
        identity = null;
        return ok(null);
      default:
        return invoke(data);
    }
  };
  return { base, calls, requests };
}

test("first run: declining the disclaimer blocks sign-in; agreeing sends the email code and finishes", async () => {
  const { base, calls, requests } = accountHost();
  const app = await open(FIXTURE, { ...DESKTOP, host: { handlers: base.handlers } });

  await app.waitFor("label:account-auth-email-input");
  expect(app.shows("text:Use on this device only")).toBe(true);
  expect(app.shows("label:account-auth-github")).toBe(true);

  await app.type("account-auth-email-input", "me@example.com");
  await app.press("label:account-auth-continue");
  await app.waitFor("remote-disclaimer-modal");
  expect(calls).not.toContain("account_email_start");

  // Declining refuses sign-in without contacting the host.
  await app.press("remote-disclaimer-decline");
  await app.waitFor("remote-disclaimer-modal", { state: "gone" });
  expect(calls).not.toContain("account_email_start");

  // Continuing again opens the disclaimer; agreeing proceeds directly to the code step.
  await app.press("label:account-auth-continue");
  await app.waitFor("remote-disclaimer-agree");
  await app.press("remote-disclaimer-agree");
  await app.waitFor("text:Check your email");
  await app.waitFor("text:Enter the code we sent to me@example.com.");
  expect(requests.find(entry => entry.action === "account_email_start")?.request).toMatchObject({
    email: "me@example.com",
    locale: "en-US",
  });
  // No browser: nothing was opened and the GitHub sign-in never started.
  expect(app.openedUrls()).toEqual([]);
  expect(calls).not.toContain("account_github_start");

  // The code as the mail groups it; complete, it signs in without a press.
  await app.type("account-auth-code-input", "1234 5678");
  await app.waitFor("label:account-auth-ready");
  expect(requests.find(entry => entry.action === "account_email_verify")?.request).toEqual({
    challengeId: "ch-1",
    code: "12345678",
  });
  await app.press("label:account-auth-start");
  await app.waitFor("text:welcome done");
});

test("a wrong code says so and can be typed again; another email goes back", async () => {
  const { base } = accountHost();
  const app = await open(FIXTURE, { ...DESKTOP, host: { handlers: base.handlers } });
  await app.type("account-auth-email-input", "me@example.com");
  await app.press("label:account-auth-continue");
  await app.waitFor("remote-disclaimer-agree");
  await app.press("remote-disclaimer-agree");
  await app.type("account-auth-code-input", "00000000");
  await app.press("label:account-auth-verify");
  await app.waitFor("text:That code didn't work. Check it or send a new one.");
  // Another code waits for the service's retry-after.
  await app.waitFor("text:Send a new code in 60 s");
  await app.press("label:account-auth-other-email");
  await app.waitFor("label:account-auth-email-input");
});

test("refusals are worded by their code", async () => {
  const { base } = accountHost({ rateLimited: true });
  const app = await open(FIXTURE, { ...DESKTOP, host: { handlers: base.handlers } });
  await app.type("account-auth-email-input", "me@example.com");
  await app.press("label:account-auth-continue");
  await app.waitFor("remote-disclaimer-agree");
  await app.press("remote-disclaimer-agree");
  await app.waitFor("text:Too many attempts. Wait a minute and try again.");
});

test("email delivery failure surfaces the localized unavailable guidance", async () => {
  const { base } = accountHost({ emailDeliveryFailed: true });
  const app = await open(FIXTURE, { ...DESKTOP, host: { handlers: base.handlers } });
  await app.type("account-auth-email-input", "me@example.com");
  await app.press("label:account-auth-continue");
  await app.waitFor("remote-disclaimer-agree");
  await app.press("remote-disclaimer-agree");
  await app.waitFor("text:Could not send the verification email right now. Please try again later or sign in with GitHub.");
});

test("use on this device only leaves the sign-in without an account", async () => {
  const { base, calls } = accountHost();
  const app = await open(FIXTURE, { ...DESKTOP, host: { handlers: base.handlers } });
  await app.waitFor("label:account-auth-local-only");
  await app.press("label:account-auth-local-only");
  await app.waitFor("text:local only");
  expect(calls).not.toContain("account_email_start");
  expect(calls).not.toContain("account_github_start");
});

test("the account dialog requires agreeing to the disclaimer before opening, then signs in with the code", async () => {
  const { base } = accountHost();
  const app = await open(FIXTURE, { ...DESKTOP, host: { handlers: base.handlers } });
  await app.press("label:account-auth-local-only");
  await app.press("Open account");
  await app.waitFor("remote-disclaimer-modal");
  expect(app.shows("label:account-auth-modal")).toBe(false);
  await app.press("remote-disclaimer-decline");
  await app.waitFor("remote-disclaimer-modal", { state: "gone" });
  expect(app.shows("label:account-auth-modal")).toBe(false);

  await app.press("Open account");
  await app.waitFor("remote-disclaimer-agree");
  await app.press("remote-disclaimer-agree");
  await app.waitFor("label:account-auth-modal");
  await app.type("account-auth-email-input", "me@example.com");
  await app.press("label:account-auth-continue");
  await app.type("account-auth-code-input", "12345678");
  // Signed in: the dialog closes with a toast; reopened, it names the account without re-prompting.
  await app.waitFor("text:Signed in as me@example.com");
  await app.press("Open account");
  await app.waitFor("text:Signed in as me@example.com");
  expect(app.shows("remote-disclaimer-modal")).toBe(false);
  expect(app.texts().some(text => text.includes(HANDLE) || text.includes("email-7"))).toBe(false);
  await app.press("label:account-auth-sign-out");
  await app.waitFor("label:account-auth-continue");
});

test("GitHub is the secondary sign-in and the only one in the browser", async () => {
  const fullUrl =
    "https://github.com/login/oauth/authorize?client_id=Ov23liwg8wrxNg1UopOX&redirect_uri=https%3A%2F%2Fauth.openbitfun.com%2Fapi%2Fv1%2Fauth%2Fgithub%2Fcallback&scope=&state=abc&code_challenge=def&code_challenge_method=S256";
  const { base } = accountHost({ githubAuthorizationUrl: fullUrl });
  const app = await open(FIXTURE, { ...DESKTOP, host: { handlers: base.handlers } });
  await app.press("label:account-auth-local-only");
  await app.press("Open account");
  await app.waitFor("remote-disclaimer-agree");
  await app.press("remote-disclaimer-agree");
  await app.waitFor("label:account-auth-modal");
  await app.press("label:account-auth-github");
  await app.waitFor("text:Finish in your browser");
  expect(app.openedUrls()).toContain(fullUrl);
  await app.press("label:home-github-copy-link");
  await app.waitUntil(() => app.clipboard() === fullUrl);
  await app.press("label:home-github-poll");
  await app.press("label:home-github-poll");
  await app.waitFor("text:Signed in as octocat");
});

test("GitHub sign-in rejects truncated or corrupted redirect_uri before opening the browser", async () => {
  const brokenUrl =
    "https://github.com/login/oauth/authorize?client_id=Ov23liwg8wrxNg1UopOX&redirect_uri=https%3A%2F%2Fauth.openbitfun.com";
  const { base } = accountHost({ githubAuthorizationUrl: brokenUrl });
  const app = await open(FIXTURE, { ...DESKTOP, host: { handlers: base.handlers } });
  await app.press("label:account-auth-local-only");
  await app.press("Open account");
  await app.waitFor("remote-disclaimer-agree");
  await app.press("remote-disclaimer-agree");
  await app.waitFor("label:account-auth-modal");
  await app.press("label:account-auth-github");
  await app.waitFor("text:The sign-in service returned an invalid GitHub authorization URL.");
  expect(app.openedUrls()).toEqual([]);
});

const JOIN_ID = "a".repeat(64);
const SERVER_ADDRESS = "192.168.1.10:19730";
const TEST_ACCESS_KEY = " abcd ";

async function openJoinDialog(host: ReturnType<typeof accountHost>) {
  const app = await open(FIXTURE, { ...DESKTOP, host: { handlers: host.base.handlers } });
  await app.press("label:account-auth-local-only");
  await app.press("Open JBots account");
  await app.waitFor("label:account-join-access-key");
  expect(app.shows("remote-disclaimer-modal")).toBe(false);
  return app;
}

test("device-group identity is not treated as an email identity", () => {
  expect(readAccountIdentity({ provider: "device_group", displayName: "Team devices" })?.provider).toBe("device_group");
});

test("unconfigured JBots sends the address, unchanged password and automatic device name only to the local host", async () => {
  const host = accountHost({
    transactionId: JOIN_ID,
    githubAuthorizationUrl: "https://account.example/unused",
    pollStatuses: ["authorized"],
  });
  const app = await openJoinDialog(host);
  expect(app.shows("label:account-join-device-name")).toBe(false);
  expect(app.shows("text:Fixture Desktop")).toBe(false);
  expect(app.shows("label:account-auth-email-input")).toBe(false);
  expect(app.shows("label:account-auth-github")).toBe(false);

  await app.type("account-join-access-key", TEST_ACCESS_KEY);
  await app.submit("account-join-access-key");
  expect(host.calls).not.toContain("account_github_start");
  await app.type("account-join-server-address", ` ${SERVER_ADDRESS} `);
  await app.submit("account-join-access-key");
  // The host asked for a 60-second interval; the first check must not wait for it.
  await app.waitFor("text:Signed in as Team devices");
  await app.waitFor("label:account-auth-modal", { state: "gone" });
  expect(host.requests.find(entry => entry.action === "account_github_start")?.raw).toEqual({
    request: { serverAddress: SERVER_ADDRESS, accessKey: TEST_ACCESS_KEY, deviceName: "Fixture Desktop" },
  });
  expect(host.requests.filter(entry => entry.action === "account_github_poll").map(entry => entry.request)).toEqual([
    { transactionId: JOIN_ID },
  ]);
  expect(host.calls).not.toContain("account_email_start");
  expect(host.calls).not.toContain("fleet_call");
  expect(app.openedUrls()).toEqual([]);
  expect(app.texts().some(text => text.includes(TEST_ACCESS_KEY))).toBe(false);
});

test("JBots accepts up to 256 characters and polls the connection at the host interval", async () => {
  const host = accountHost({ transactionId: JOIN_ID, pollIntervalSeconds: 1, pollStatuses: ["pending", "authorized"] });
  const app = await openJoinDialog(host);
  const serverAddress = "jbots.example:19730";
  const maxPassword = "x".repeat(256);
  await app.type("account-join-server-address", serverAddress);
  for (const invalid of ["😀".repeat(5), maxPassword + "x"]) {
    await app.type("account-join-access-key", invalid);
    await app.submit("account-join-access-key");
    expect(host.calls).not.toContain("account_github_start");
    await app.clear("account-join-access-key");
  }
  await app.type("account-join-access-key", maxPassword);
  await app.press("label:account-join-connect");
  await app.waitFor("text:Signed in as Team devices");
  expect(host.requests.filter(entry => entry.action === "account_github_start").map(entry => entry.raw)).toEqual([
    { request: { serverAddress, accessKey: maxPassword, deviceName: "Fixture Desktop" } },
  ]);
  expect(host.calls.filter(action => action === "account_github_poll")).toHaveLength(2);
});

test("JBots keeps the address on retry, clears the password and cancels a pending connection", async () => {
  const host = accountHost({ transactionId: JOIN_ID, pollStatuses: ["expired", "pending"] });
  const app = await openJoinDialog(host);
  await app.type("account-join-server-address", SERVER_ADDRESS);
  await app.type("account-join-access-key", TEST_ACCESS_KEY);
  await app.press("label:account-join-connect");
  await app.waitFor("text:Sign-in expired. Re-enter the binding password to try again.");
  expect(app.value("account-join-server-address")).toBe(SERVER_ADDRESS);
  expect(app.value("account-join-access-key") ?? "").toBe("");
  await app.type("account-join-access-key", "retry-fixture-key");
  await app.press("label:account-join-connect");
  await app.waitUntil(() => host.calls.filter(action => action === "account_github_poll").length === 2);
  await app.waitFor("text:Connecting");
  expect(app.shows("label:account-join-access-key")).toBe(false);
  expect(app.shows("label:account-join-check")).toBe(false);
  expect(host.requests.filter(entry => entry.action === "account_github_start").map(entry => entry.raw)).toEqual([
    { request: { serverAddress: SERVER_ADDRESS, accessKey: TEST_ACCESS_KEY, deviceName: "Fixture Desktop" } },
    { request: { serverAddress: SERVER_ADDRESS, accessKey: "retry-fixture-key", deviceName: "Fixture Desktop" } },
  ]);
  await app.press("label:account-join-cancel");
  await app.waitFor("label:account-auth-modal", { state: "gone" });
  await app.press("Open JBots account");
  await app.waitFor("label:account-join-access-key");
  expect(app.value("account-join-access-key") ?? "").toBe("");
  expect(host.calls.filter(action => action === "account_github_poll")).toHaveLength(2);
});

test("JBots honors expiresAt even before any poll", async () => {
  const host = accountHost({ transactionId: JOIN_ID, joinExpiresAt: 1 });
  const app = await openJoinDialog(host);
  await app.type("account-join-server-address", SERVER_ADDRESS);
  await app.type("account-join-access-key", TEST_ACCESS_KEY);
  await app.press("label:account-join-connect");
  await app.waitFor("text:Sign-in expired. Re-enter the binding password to try again.");
  expect(host.calls).not.toContain("account_github_poll");
});

test("JBots clears the key on failure and on cancel without echoing host diagnostics", async () => {
  const host = accountHost({ transactionId: JOIN_ID, joinStartError: `Refused ${TEST_ACCESS_KEY}` });
  const app = await openJoinDialog(host);
  await app.type("account-join-server-address", SERVER_ADDRESS);
  await app.type("account-join-access-key", TEST_ACCESS_KEY);
  await app.press("label:account-join-connect");
  await app.waitFor("text:Could not connect to the device group. Try again.");
  expect(app.value("account-join-access-key") ?? "").toBe("");
  expect(app.texts().some(text => text.includes(TEST_ACCESS_KEY))).toBe(false);
  expect(host.calls).not.toContain("account_github_poll");
  await app.type("account-join-access-key", "unsubmitted-fixture-key");
  await app.press("label:account-join-cancel");
  await app.waitFor("label:account-auth-modal", { state: "gone" });
  await app.press("Open JBots account");
  await app.waitFor("label:account-join-access-key");
  expect(app.value("account-join-access-key") ?? "").toBe("");
  expect(host.calls.filter(action => action === "account_github_start")).toHaveLength(1);
});

test("JBots does not offer or send a key through a remote connection in a desktop shell", async () => {
  const host = accountHost({ transactionId: JOIN_ID });
  const app = await open(FIXTURE, { ...DESKTOP, host: { handlers: host.base.handlers } });
  await app.press("label:account-auth-local-only");
  await app.press("Open JBots over Link");
  await app.waitFor("text:Connect to a device group in the desktop app.");
  expect(app.shows("label:account-join-access-key")).toBe(false);
  expect(app.shows("label:account-join-connect")).toBe(false);
  expect(host.calls).not.toContain("account_github_start");
  expect(host.calls).not.toContain("account_github_poll");
  expect(app.openedUrls()).toEqual([]);
});

test("JBots with the account service disabled neither opens the dialog nor contacts the account host", async () => {
  const host = accountHost();
  const app = await open(FIXTURE, { ...DESKTOP, host: { handlers: host.base.handlers } });
  await app.press("label:account-auth-local-only");
  const count = host.calls.length;
  await app.press("Open disabled account");
  expect(app.shows("label:account-auth-modal")).toBe(false);
  expect(app.shows("remote-disclaimer-modal")).toBe(false);
  expect(host.calls.slice(count).some(action => action.startsWith("account_"))).toBe(false);
  expect(app.openedUrls()).toEqual([]);
});
