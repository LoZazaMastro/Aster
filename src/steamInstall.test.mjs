import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const code = readFileSync(new URL("../src-tauri/src/steam_install_client.js", import.meta.url), "utf8");
const timing = readFileSync(new URL("../src-tauri/src/steam_install_timing.js", import.meta.url), "utf8");
const playerCheck = readFileSync(new URL("../src-tauri/src/steam_install_player.js", import.meta.url), "utf8");
const appid = 123;
const libraries = [..."CDEFG"].map((drive, i) => ({
  nFolderIndex: i * 3, bIsMounted: true, strFolderPath: drive + ":\\Steam Library",
  bIsDefaultFolder: i === 0, nFreeSpace: 256, vecApps: [],
}));
const request = { appid, location: libraries[4].strFolderPath, player: 7, page: 9001 };
const config = {
  currentAppID: appid, eInstallState: 7, rgApps: [{ nAppID: appid }], iInstallFolder: 0,
  bCanChangeInstallFolder: true, nDiskSpaceRequired: 25, nDiskSpaceAvailable: 256,
};

function fixture(opts = {}) {
  let now = 0, checks = 0, failures = 0, reads = 0;
  const identity = { player: 7, friend: 7, page: 9001, ...opts.identity };
  let dismissReads = 0;
  let info = opts.previous ?? { eInstallState: 0 };
  const events = [];
  const client = {
    WebChat: { GetCurrentUserAccountID: async () => opts.legacyUser?.() ?? identity.player },
    InstallFolder: { GetInstallFolders: () => opts.folders?.(++checks) ?? libraries },
    Installs: {
      GetInstallManagerInfo() {
        now += opts.readMs ?? 0;
        opts.onRead?.(identity, ++reads);
        if (events.at(-1)?.[0] === "dismiss" && opts.afterDismiss) {
          info = opts.afterDismiss(info, ++dismissReads);
        }
        if (info.eInstallState === 15 && ++failures === 2 && opts.replaceFailure) info = opts.replaceFailure;
        return info;
      },
      OpenInstallWizard(ids, device) {
        events.push([device === "0" ? "open" : "wrong-device", ...ids]);
        info = { ...config, ...opts.open };
      },
      SetCreateShortcuts() { events.push(["changed-shortcut-preferences"]); },
      SetInstallFolder(index) {
        events.push(["select", index]);
        info = { ...info, iInstallFolder: index, ...opts.select };
      },
      ContinueInstall() {
        events.push(["continue", info.currentAppID, info.eInstallState, info.iInstallFolder]);
        const license = info.eInstallState === 8;
        info = { ...info, eInstallState: (license ? opts.afterLicense : opts.after) ?? 9, ...opts.next };
        if (license ? opts.lostLicenseReply : opts.lostReply) throw Error("connection lost");
      },
      CancelInstall() {
        events.push(["dismiss", info.eInstallState]);
        if (opts.lostDismissal) throw Error("connection lost");
        if (!opts.afterDismiss) info = { eInstallState: 0 };
      },
    },
  };
  const run = runInNewContext("(input) => (" + timing + ")(input," + playerCheck + "," + code + ")", {
    SteamClient: client, Date: { now: () => now },
    performance: { get timeOrigin() { return identity.page; }, now: () => opts.clock ? opts.clock(now) : now },
    g_FriendsUIApp: opts.legacy ? undefined : {
      IsLoadedInClientSharedJSContext: () => true,
      CMInterface: { steamid: { GetAccountID: () => identity.player } },
      FriendStore: { self: { get accountid() { return identity.friend; } } },
    },
    setTimeout(callback, ms) { now += ms; callback(); },
  });
  return { run, events, identity, elapsed: () => now, wait: ms => { now += ms; },
    replace: value => { info = { ...info, ...value }; } };
}

test("wizard phases separate configuration and verified consent with no extra commands", async () => {
  for (const license of [true, false]) {
    const { run, events, wait } = fixture({ after: 8, readMs: 5 });
    const pending = await run(request);
    assert.equal(pending.status, "license");
    assert.deepEqual({ ...pending.wizardMs }, { open: 5, config: 10, select: 15, advance: 20, license: 95, finish: 95 });
    wait(120_000);
    assert.deepEqual(events, [["open", appid], ["select", 12], ["continue", appid, 7, 12]]);
    const result = await run({ ...request, folder: pending.folder, license });
    assert.equal(result.status, license ? "submitted" : "canceled");
    assert.deepEqual({ ...result.wizardMs }, license
      ? { reply: 120100, submitted: 120105, finish: 120105 }
      : { reply: 120100, finish: 120105 });
    assert.equal(events.length, 4);
    assert.deepEqual(events.at(-1), license ? ["continue", appid, 8, 12] : ["dismiss", 8]);
  }
});

test("an unrelated dialog, changed player or missing clock never generates a false wizard timeline", async () => {
  const busy = fixture({ previous: config });
  assert.equal((await busy.run(request)).wizardMs, undefined);
  assert.deepEqual(busy.events, []);
  const changed = fixture({ after: 8 });
  const pending = await changed.run(request);
  changed.identity.player++;
  const reply = await changed.run({ ...request, folder: pending.folder, license: true });
  assert.equal(reply.wizardMs, undefined);
  assert.equal(changed.events.length, 3);
  for (const clock of [() => { throw Error("unavailable"); }, () => NaN, t => -t, t => t * 10]) {
    const { run, events } = fixture({ readMs: 5, clock });
    const result = await run(request);
    assert.equal(result.status, "submitted");
    assert.equal(result.wizardMs, undefined);
    assert.deepEqual(events, [["open", appid], ["select", 12], ["continue", appid, 7, 12]]);
  }
});

test("already selected folders and ambiguous requests are not reported as changes or confirmations", async () => {
  const same = fixture({ open: { iInstallFolder: 12 } });
  const result = await same.run(request);
  assert.deepEqual({ ...result.wizardMs }, { open: 0, config: 0, advance: 0, submitted: 65, finish: 65 });
  const lost = fixture({ lostReply: true });
  const failure = await lost.run(request);
  assert.equal(failure.status, "failed");
  assert.deepEqual({ ...failure.wizardMs }, { open: 0, config: 0, select: 0, advance: 0, finish: 0 });
  assert.equal(lost.events.length, 3);
});

test("a replacement client or player cannot inherit either license answer", async () => {
  for (const change of [{ player: 8, friend: 8 }, { player: 0 }, { friend: 8 }, { page: 9002 }]) {
    for (const license of [true, false]) {
      const { run, events, identity } = fixture({ after: 8 });
      const pending = await run(request);
      assert.equal(pending.status, "license");
      assert.equal(pending.page, request.page);
      Object.assign(identity, change);
      const before = events.length;
      const reply = { ...request, folder: pending.folder, license };
      assert.equal((await run(reply)).status, "unavailable");
      assert.equal(events.length, before);
    }
  }
});

test("player changes during the final wizard lookup cannot send a command", async () => {
  for (const legacy of [true, false]) for (const license of [true, false]) {
    const { run, events } = fixture({
      legacy,
      previous: { ...config, eInstallState: 8, iInstallFolder: 12 },
      onRead(identity) { identity.player = identity.friend = 8; },
    });
    assert.equal((await run({ ...request, folder: 12, license })).status, "unavailable");
    assert.deepEqual(events, []);
  }
});

test("a legacy identity reader cannot overrule disagreement or sign in for another player", async () => {
  const previous = { ...config, eInstallState: 8, iInstallFolder: 12 };
  for (const id of [0, "7", 8, undefined, 7]) {
    const { run, events } = fixture({ previous, legacy: true, identity: { player: id } });
    const result = await run({ ...request, folder: 12, license: true });
    assert.equal(result.status, id === 7 ? "submitted" : "unavailable");
    assert.equal(events.length, id === 7 ? 1 : 0);
  }
  const mismatch = fixture({ previous, identity: { friend: 8 }, legacyUser: () => 7 });
  assert.equal((await mismatch.run({ ...request, folder: 12, license: false })).status, "unavailable");
  assert.deepEqual(mismatch.events, []);
});

test("an account switch while selecting a library cannot touch the next player's wizard", async () => {
  for (const changeAt of [1, 2, 3, 4]) {
    const { run, events } = fixture({
      onRead(identity, read) { if (read === changeAt) identity.player = identity.friend = 8; },
    });
    assert.notEqual((await run(request)).status, "submitted");
    assert.deepEqual(events.map(([action]) => action), changeAt === 1 ? [] : changeAt === 4 ? ["open", "select"] : ["open"]);
  }
});

test("list only local mounted libraries and disclose no titles", async () => {
  const { run, events } = fixture({ folders: () => [
    { ...libraries[0], vecApps: [{ nAppID: 8 }] },
    { ...libraries[1], bIsMounted: false },
    { ...libraries[2], strFolderPath: "\\\\host\\share" },
  ] });
  const result = await run({});
  assert.deepEqual(JSON.parse(JSON.stringify(result.libraries)), [
    { location: libraries[0].strFolderPath, freeBytes: 256, isDefault: true },
  ]);
  assert.deepEqual(events, []);
});

test("use the chosen folder index, even with gaps and a different default", async () => {
  for (const f of libraries) {
    const { run, events } = fixture();
    assert.equal((await run({ ...request, location: f.strFolderPath })).status, "submitted");
    const selection = f.nFolderIndex ? [["select", f.nFolderIndex]] : [];
    assert.deepEqual(events, [["open", appid], ...selection, ["continue", appid, 7, f.nFolderIndex]]);
  }
});

test("Steam authorizes a borrowed copy through the same configuration step without changing the owner", async () => {
  const { run, events } = fixture({ open: {
    rgApps: undefined, rgAppIDs: [{ nAppID: appid }], bIsBorrowed: true,
  } });
  assert.equal((await run(request)).status, "submitted");
  assert.deepEqual(events, [["open", appid], ["select", 12], ["continue", appid, 7, 12]]);
});

test("ShowConfig can identify the single target before Steam selects a current app", async () => {
  for (const currentAppID of [0, undefined]) {
    const { run, events } = fixture({ open: { currentAppID }, next: { currentAppID: appid } });
    assert.equal((await run(request)).status, "submitted");
    assert.deepEqual(events, [["open", appid], ["select", 12], ["continue", currentAppID, 7, 12]]);
    for (const change of [{ rgApps: [] }, { rgApps: [{ nAppID: 456 }] }, { eInstallState: 8 }]) {
      const other = fixture({ open: { currentAppID, ...change } });
      assert.notEqual((await other.run(request)).status, "submitted");
      assert.deepEqual(other.events, [["open", appid]]);
    }
  }
});

test("acknowledge a failed Steam install only if it arose here and still names our one game", async () => {
  const failure = { ...config, eInstallState: 15, eAppError: 17 };
  const existing = fixture({ previous: failure });
  assert.equal((await existing.run(request)).status, "busy");
  assert.deepEqual(existing.events, []);
  const fresh = fixture({ next: { ...failure, iInstallFolder: libraries[4].nFolderIndex } });
  const result = await fresh.run(request);
  assert.equal(result.status, "failed");
  assert.equal(result.error, 17);
  assert.deepEqual(fresh.events, [["open", appid], ["select", 12], ["continue", appid, 7, 12], ["dismiss", 15]]);
  for (const change of [
    { currentAppID: 0 }, { currentAppID: 456 }, { rgApps: [{ nAppID: 456 }] },
    { bIsBackupInstall: true }, { eInstallState: 8 }, { eInstallState: 7 }, { eInstallState: 0 },
  ]) {
    const replaced = fixture({ open: failure, replaceFailure: { ...failure, ...change } });
    assert.equal((await replaced.run(request)).status, "failed");
    assert.deepEqual(replaced.events, [["open", appid]]);
  }
});

test("Only a confirmed failure in the chosen Steam library explains a space refusal", async () => {
  const selected = libraries[4].nFolderIndex;
  for (const [folder, code, expected] of [
    [selected, 12, 12], [selected, 43, 43], [selected, "12", null], [selected, 0, null],
    [selected, 57, null], [config.iInstallFolder, 12, null], [undefined, 12, null],
  ]) {
    const client = fixture({ next: { eInstallState: 15, iInstallFolder: folder, eAppError: code } });
    const result = await client.run(request);
    assert.equal(result.status, "failed");
    assert.equal(result.error, expected);
    assert.deepEqual(client.events, [["open", appid], ["select", selected], ["continue", appid, 7, selected], ["dismiss", 15]]);
  }
});

test("no implicit location, reinstallation or takeover of an existing wizard", async () => {
  for (const [opts, input] of [
    [{ folders: () => [libraries[0]] }, { appid }],
    [{}, { ...request, expires: -1 }],
    [{}, { appid, location: "X:\\Not registered" }],
    [{ folders: () => [{ ...libraries[4], vecApps: [{ nAppID: appid }] }] }, request],
    [{ previous: config }, request],
  ]) {
    const { run, events } = fixture(opts);
    assert.notEqual((await run(input)).status, "submitted");
    assert.deepEqual(events, []);
  }
});

test("reject remapped destinations, unconfirmed selections and insufficient space", async () => {
  for (const opts of [
    { folders: n => n >= 3 ? libraries.slice(0, 3) : libraries },
    { select: { iInstallFolder: 0 } },
    { open: { bCanChangeInstallFolder: false } },
    { open: { nDiskSpaceAvailable: 25 } },
    { open: { nDiskSpaceRequired: 0 } },
  ]) {
    const { run, events } = fixture(opts);
    assert.notEqual((await run(request)).status, "submitted");
    assert.equal(events.some(([op]) => op === "continue"), false);
    assert.deepEqual(events.at(-1), ["dismiss", 7]);
  }
});

test("never continue or cancel a different title, bundle or backup", async () => {
  for (const open of [
    { currentAppID: 999 }, { rgApps: [] }, { rgApps: [{ nAppID: appid }, { nAppID: 999 }] },
    { rgAppIDs: [{ nAppID: 999 }] }, { bIsBackupInstall: true },
  ]) {
    const { run, events } = fixture({ open });
    assert.equal((await run(request)).status, "busy");
    assert.deepEqual(events, [["open", appid]]);
  }
});

test("never accept sign-in, license, product key, media or agreement prompts", async () => {
  for (const state of [3, 4, 6, 8, 11, 13]) {
    const { run, events } = fixture({ open: { eInstallState: state } });
    assert.equal((await run(request)).status, "confirmation");
    assert.deepEqual(events, [["open", appid], ["dismiss", state]]);
  }
  const { run, events } = fixture({ select: { eInstallState: 8 } });
  assert.equal((await run(request)).status, "confirmation");
  assert.deepEqual(events, [["open", appid], ["select", 12], ["dismiss", 8]]);
});

test("pause only after configuration and await an explicit answer for this title and library", async () => {
  for (const license of [true, false]) {
    const { run, events } = fixture({ after: 8 });
    const pending = await run(request);
    assert.equal(pending.status, "license");
    assert.equal(pending.folder, 12);
    assert.deepEqual(events, [["open", appid], ["select", 12], ["continue", appid, 7, 12]]);
    const reply = { ...request, folder: pending.folder, license };
    assert.equal((await run(reply)).status, license ? "submitted" : "canceled");
    assert.deepEqual(events.at(-1), license ? ["continue", appid, 8, 12] : ["dismiss", 8]);
    assert.equal((await run(reply)).status, "busy");
    assert.equal(events.length, 4);
  }
});

test("declining a license waits for the same wizard to close before reporting cancellation", async () => {
  for (const closed of [
    { eInstallState: 0 }, { eInstallState: 16, currentAppID: 0, rgApps: [] },
    { ...config, eInstallState: 16 },
  ]) {
    const { run, events, elapsed } = fixture({ after: 8, afterDismiss: (info, n) => n < 3 ? info : closed });
    const { folder } = await run(request);
    const start = elapsed();
    assert.equal((await run({ ...request, folder, license: false })).status, "canceled");
    assert.equal(elapsed() - start, 130);
    assert.deepEqual(events.slice(3), [["dismiss", 8]]);
  }
});

test("dismissal never retries or reports success on missing, foreign or ambiguous replies", async () => {
  for (const opts of [
    { lostDismissal: true }, { afterDismiss() { throw Error("no reply"); } },
    { afterDismiss: () => undefined }, { afterDismiss: info => info },
    ...[{ eInstallState: 14 }, { eInstallState: 9 }, { eInstallState: 7 }, { iInstallFolder: 9 },
      { eInstallState: 16, currentAppID: 456 }, { eInstallState: 0, rgApps: [{ nAppID: 456 }] },
      { eInstallState: 16, bIsBackupInstall: true }, { eInstallState: 16, rgAppIDs: [{ nAppID: 456 }] },
    ].map(change => ({ afterDismiss: info => ({ ...info, ...change }) })),
  ]) {
    const { run, events, elapsed } = fixture({ after: 8, ...opts });
    const { folder } = await run(request);
    const expires = elapsed() + 85;
    assert.equal((await run({ ...request, folder, license: false, expires })).status, "failed");
    assert.ok(elapsed() <= expires);
    assert.deepEqual(events.slice(3), [["dismiss", 8]]);
  }
});

test("only an unsubmitted loading wizard can be dismissed within the cleanup deadline", async () => {
  for (const eInstallState of [1, 2, 5, 12]) {
    const slow = fixture({ open: { eInstallState }, afterDismiss: info => info });
    assert.equal((await slow.run(request)).status, "timeout");
    assert.equal(slow.elapsed(), 9000);
    assert.deepEqual(slow.events, [["open", appid], ["dismiss", eInstallState]]);
    for (const open of [{ eInstallState, currentAppID: 0 }, { eInstallState, bIsBackupInstall: true }]) {
      const unknown = fixture({ open });
      assert.equal((await unknown.run(request)).status, "timeout");
      assert.deepEqual(unknown.events, [["open", appid]]);
    }
    const sent = fixture({ after: eInstallState });
    assert.equal((await sent.run(request)).status, "timeout");
    assert.equal(sent.events.some(([action]) => action === "dismiss"), false);
  }
});

test("a stale license reply cannot advance or dismiss another installation", async () => {
  for (const license of [true, false]) {
    for (const change of [
      { currentAppID: 456 }, { rgApps: [] }, { rgAppIDs: [{ nAppID: 456 }] },
      { bIsBackupInstall: true }, { iInstallFolder: 0 },
      ...[0, 3, 4, 6, 7, 9, 11, 13, 14].map(eInstallState => ({ eInstallState })),
    ]) {
      const { run, events, replace } = fixture({ after: 8 });
      const { folder } = await run(request);
      replace(change);
      assert.equal((await run({ ...request, folder, license })).status, "busy");
      assert.equal(events.length, 3);
    }
  }
});

test("refuse invalid, expired or remapped license replies without restarting the wizard", async () => {
  for (const invalid of [{ folder: 3 }, { license: null }, { license: 1 }, { license: "true" }, { expires: -1 }]) {
    const { run, events } = fixture({ after: 8 });
    const { folder } = await run(request);
    assert.notEqual((await run({ ...request, folder, license: true, ...invalid })).status, "submitted");
    assert.equal(events.length, 3);
  }
  let mounted = libraries;
  const { run, events } = fixture({ after: 8, folders: () => mounted });
  const { folder } = await run(request);
  mounted = [{ ...libraries[4], nFolderIndex: 9 }];
  assert.equal((await run({ ...request, folder, license: true })).status, "confirmation");
  assert.equal(events.length, 3);
});

test("a stalled or ambiguous license reply cannot cause repeated ContinueInstall or cancellation", async () => {
  for (const opt of [{ afterLicense: 8 }, { lostLicenseReply: true }, { afterLicense: 11 }]) {
    const { run, events } = fixture({ after: 8, ...opt });
    const { folder } = await run(request);
    assert.notEqual((await run({ ...request, folder, license: true })).status, "submitted");
    assert.equal(events.length, 4);
    assert.deepEqual(events.at(-1), ["continue", appid, 8, 12]);
  }
});

test("no retries on stalled, failed, canceled or ambiguous requests", async () => {
  for (const opts of [
    { open: { eInstallState: 2 } }, { after: 7 }, { after: 15 }, { after: 16 }, { lostReply: true },
  ]) {
    const { run, events } = fixture(opts);
    assert.notEqual((await run(request)).status, "submitted");
    assert.equal(events.filter(([op]) => op === "open").length, 1);
    assert.ok(events.filter(([op]) => op === "continue").length <= 1);
  }
});


test("reserve the other downloads without treating unknown figures as zero", async () => {
  for (const [open, requestFields, expected] of [
    [{ nDiskSpaceAvailable: 100 }, { reserved: 75 }, "space"],
    [{ nDiskSpaceAvailable: 100 }, { reserved: 74 }, "submitted"],
    [{ nDiskSpaceAvailable: 100 }, { reserved: 10, localFree: 34 }, "space"],
    [{ nDiskSpaceAvailable: "100", nDiskSpaceRequired: "25" }, { reserved: 5, localFree: null }, "submitted"],
    [{ nDiskSpaceAvailable: 0 }, {}, "space"],
    [{ nDiskSpaceAvailable: null }, {}, "failed"],
    [{ nDiskSpaceRequired: true }, {}, "failed"],
    [{ nDiskSpaceAvailable: -1 }, {}, "failed"],
    [{ nDiskSpaceRequired: "9.1" }, {}, "failed"],
    [{ nDiskSpaceRequired: "9007199254740992" }, {}, "failed"],
    [{ nDiskSpaceRequired: 25 }, { reserved: -1 }, "failed"],
  ]) {
    const { run, events } = fixture({ open });
    const result = await run({ ...request, ...requestFields });
    assert.equal(result.status, expected);
    if (expected === "submitted") assert.equal(result.diskBytes, 25);
    assert.equal(events.filter(([event]) => event === "continue").length, Number(expected === "submitted"));
  }
  const { run } = fixture({ after: 8 });
  const result = await run(request);
  assert.equal(result.status, "license");
  assert.equal(result.diskBytes, 25);
});
